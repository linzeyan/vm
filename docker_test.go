package main

import (
	"bytes"
	"encoding/binary"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"net/http/httptest"
	"path"
	"reflect"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"
)

// fakeDocker answers every request with what handle does.
func fakeDocker(t *testing.T, handle http.HandlerFunc) *dockerAPI {
	t.Helper()
	s := httptest.NewServer(handle)
	t.Cleanup(s.Close)
	return newDockerAPI(func(network, address string) (net.Conn, error) {
		if network != "unix" || address != dockerSocket {
			t.Errorf("Docker is not at %s %s", network, address)
		}
		return net.Dial("tcp", s.Listener.Addr().String())
	})
}

func TestContainersAreListedByName(t *testing.T) {
	d := fakeDocker(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1.46/containers/json" || r.URL.Query().Get("all") != "1" {
			t.Errorf("asked for %s", r.URL)
		}
		fmt.Fprint(w, `[
			{"Id":"b","Names":["/web"],"Image":"nginx","ImageID":"i","Created":7,"State":"running","Status":"Up 2 minutes","Ports":[
				{"IP":"0.0.0.0","PrivatePort":80,"PublicPort":8080,"Type":"tcp"},
				{"IP":"::","PrivatePort":80,"PublicPort":8080,"Type":"tcp"},
				{"PrivatePort":443,"Type":"tcp"},
				{"IP":"0.0.0.0","PrivatePort":53,"PublicPort":53,"Type":"udp"}],
				"Labels":{"com.docker.compose.project":"shop","com.docker.compose.service":"web"},
				"Mounts":[{"Type":"volume","Name":"files"},{"Type":"bind","Source":"/mnt/c"}],
				"NetworkSettings":{"Networks":{"shop_default":{"IPAddress":"172.18.0.2"},"bridge":{"IPAddress":""}}}},
			{"Id":"a","Names":["/web/store","/db"],"Image":"postgres:18","State":"exited","Status":"Exited (137) 3 days ago"},
			{"Id":"c","Names":["/k3d-vm-server-0"],"State":"running","Status":"Up","Ports":[{"PrivatePort":6443,"PublicPort":6443,"Type":"tcp"},
				{"PrivatePort":80,"Type":"tcp"}],"Labels":{"app":"k3d","k3d.cluster":"vm"}},
			{"Id":"d","Names":["/other-server-0"],"State":"exited","Status":"Exited (0) 1 day ago","Labels":{"app":"k3d","k3d.cluster":"other"}}]`)
	})
	all, err := d.containers()
	if err != nil {
		t.Fatal(err)
	}
	want := []container{
		{ID: "a", Name: "db", Image: "postgres:18", State: "exited", Exit: 137},
		{ID: "c", Name: "k3d-vm-server-0", State: "running", Node: true, Ports: []int{6443}, webPort: 80},
		{ID: "d", Name: "other-server-0", State: "exited"},
		{
			ID: "b", Name: "web", Project: "shop", Service: "web", Image: "nginx", ImageID: "i", Created: 7, State: "running",
			Ports: []int{8080}, Volumes: []string{"files"}, Networks: []string{"bridge", "shop_default"},
			Address: "web.shop.localhost", ip: "172.18.0.2", webPort: 80,
		},
	}
	if !reflect.DeepEqual(all, want) {
		t.Errorf("got  %+v\nwant %+v", all, want)
	}
}

func TestWhatDockerRefusesIsTold(t *testing.T) {
	d := fakeDocker(t, func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusNotFound)
		fmt.Fprint(w, `{"message":"No such container: web"}`)
	})
	if _, err := d.get("/containers/web/logs", nil); err == nil || err.Error() != "No such container: web" {
		t.Errorf("got %v", err)
	}
}

func TestFollowTellsOfChangesAndWhenDockerStops(t *testing.T) {
	events, broken := make(chan string), make(chan bool, 1)
	d := fakeDocker(t, func(w http.ResponseWriter, _ *http.Request) {
		select {
		case <-broken:
			w.WriteHeader(http.StatusInternalServerError)
			return
		default:
		}
		w.(http.Flusher).Flush()
		for event := range events {
			fmt.Fprintln(w, event)
			w.(http.Flusher).Flush()
		}
	})
	news := make(chan string)
	go d.follow(news)
	next := func(what, want string) {
		t.Helper()
		select {
		case kind := <-news:
			if kind != want {
				t.Errorf("%s: got %q", what, kind)
			}
		case <-time.After(10 * time.Second):
			t.Fatalf("%s: no news", what)
		}
	}
	next("Docker answers", "")
	events <- `{"Type":"container","Action":"start"}`
	next("a container started", "container")
	broken <- true
	close(events)
	next("Docker stopped", goneNews)
	next("it is not there yet", goneNews)
}

func TestNewsBeforeDockerWasGoneDoNotMatter(t *testing.T) {
	for _, c := range []struct{ news, want string }{
		{"image", "image"},
		{"image,container,image", "container,image"},
		{"container,gone", "gone"},
		{"gone,,container", ",container,gone"},
	} {
		all := strings.Split(c.news, ",")
		news := make(chan string, len(all))
		for _, kind := range all[1:] {
			news <- kind
		}
		kinds := slices.Sorted(maps.Keys(gather(all[0], news)))
		if got := strings.Join(kinds, ","); got != c.want {
			t.Errorf("%s: got %q, want %q", c.news, got, c.want)
		}
	}
}

// What did not change is not asked again: with many images Docker takes long to tell their sizes.
func TestOnlyWhatChangedIsReadAgain(t *testing.T) {
	var asked []string
	d := fakeDocker(t, func(w http.ResponseWriter, r *http.Request) {
		asked = append(asked, strings.TrimPrefix(r.URL.Path, "/v1.46"))
		switch asked[len(asked)-1] {
		case "/images/json":
			fmt.Fprint(w, `[{"Id":"new","RepoTags":["web:2","web:1"],"Size":52400000,"Created":5},
				{"Id":"old","RepoTags":["<none>:<none>"],"RepoDigests":["web@sha256:1"],"Size":1},{"Id":"part","RepoDigests":["<none>@<none>"]}]`)
		case "/volumes":
			fmt.Fprint(w, `{"Volumes":[{"Name":"shop_db","Labels":{"com.docker.compose.project":"shop"}},{"Name":"a","Labels":null}]}`)
		case "/networks":
			fmt.Fprint(w, `[{"Name":"shop_default","Driver":"bridge","IPAM":{"Config":[{"Subnet":"172.18.0.0/16"}]},"Labels":{"com.docker.compose.project":"shop"}},
				{"Name":"host","Driver":"host","IPAM":{"Config":null}}]`)
		default:
			fmt.Fprint(w, `[]`)
		}
	})
	var now inDocker
	if err := now.look(d, map[string]bool{"": true}); err != nil {
		t.Fatal(err)
	}
	want := inDocker{
		Containers: []container{},
		Images:     []dockerImage{{ID: "part"}, {ID: "old", Names: []string{"web"}}, {ID: "new", Names: []string{"web:1", "web:2"}, MB: 52, Created: 5}},
		Volumes:    []volume{{Name: "a"}, {"shop_db", "shop"}},
		Networks:   []network{{Name: "host", Driver: "host"}, {"shop_default", "bridge", "172.18.0.0/16", "shop"}},
	}
	if fmt.Sprint(now) != fmt.Sprint(want) {
		t.Errorf("got  %+v\nwant %+v", now, want)
	}
	for _, kind := range []string{"container", "image", "volume", "network", "daemon"} {
		asked = append(asked, kind+":")
		if err := now.look(d, map[string]bool{kind: true}); err != nil {
			t.Fatal(err)
		}
	}
	if got, want := strings.Join(asked, " "), "/containers/json /images/json /volumes /networks container: /containers/json image: /images/json "+
		"volume: /volumes network: /containers/json /networks daemon:"; got != want {
		t.Errorf("asked %s", got)
	}
}

func TestPullTellsHowFarItIs(t *testing.T) {
	told := noticesOf(t, func() {
		last := followPull(strings.NewReader("alpine: Pulling from library/nginx\r\n\r\n"+
			"\x1b[1A\x1b[2K\raaaaaaaaaaaa: Already exists \r\x1b[1B\r\n"+
			"\x1b[1A\x1b[2K\rbbbbbbbbbbbb: Pulling fs layer \r\x1b[1B\r\n\x1b[1A\x1b[2K\rcccccccccccc: Pulling fs layer \r\x1b[1B\r\n"+
			"\x1b[1A\x1b[2K\rdddddddddddd: Pulling fs layer \r\x1b[1B\x1b[4A\x1b[2K\rdddddddddddd: Downloading [======>]  32B/32B\r\x1b[4B"+
			"\x1b[4A\x1b[2K\rdddddddddddd: Download complete \r\x1b[4B"+
			"\x1b[2A\x1b[2K\rbbbbbbbbbbbb: Downloading [====>      ]  4.5MB/10MB\r\x1b[2B"+
			"\x1b[1A\x1b[2K\rcccccccccccc: Downloading [>          ]  500kB/90MB\r\x1b[1B"+
			"\x1b[2A\x1b[2K\rbbbbbbbbbbbb: Download complete \r\x1b[2B\x1b[1A\x1b[2K\rcccccccccccc: Downloading [=====>     ]  40MB/90MB\r\x1b[1B"+
			"\x1b[1A\x1b[2K\rcccccccccccc: Pull complete \r\x1b[1BDigest: sha256:1\r\nError response from daemon: no room\r\n"), "nginx")
		if last != "Error response from daemon: no room" {
			t.Errorf("the last line is %q", last)
		}
	})
	if strings.Count(told, `"code":"nginx"`) != 3 {
		t.Errorf("not each one says what is downloaded: %s", told)
	}
	percents := regexp.MustCompile(`\d+`).FindAllString(told, -1)
	if got := strings.Join(percents, " "); got != "30 50 100" {
		t.Errorf("got %s: %s", got, told)
	}
}

func TestLoadIsSinceTheLastReport(t *testing.T) {
	id := strings.Repeat("0123456789abcdef", 4)
	group := "/sys/fs/cgroup/system.slice/docker-" + id + ".scope"
	all := []container{{ID: id}, {ID: "stopped", Load: 9, HeldMB: 9}}
	var used meter
	see := func(report string, load, held int) {
		t.Helper()
		if err := used.measure(report, all); err != nil {
			t.Fatal(err)
		}
		if all[0].Load != load || all[0].HeldMB != held || all[1].Load != 0 || all[1].HeldMB != 0 {
			t.Errorf("after %q: %+v", report, all)
		}
	}
	see("100.50 4 "+group+" 5000000 52428800", 0, 50)
	see("102.50 4 "+group+" 7000000 104857600", 25, 100) // 1 of 4 CPUs
	see("102.50 4 "+group+" 7000000 104857600", 0, 100)
	see("104.50 4", 0, 0)
	see("106.50 4 "+group+" 1000 475136", 0, 1)                         // It started again, with less than 1 MB.
	see("108.50 4 /sys/fs/cgroup/docker/"+id+" 4001000 1048576", 50, 1) // where there is no systemd
	if err := used.measure("", all); err == nil {
		t.Error("an empty report is no error")
	}
}

// A project of Compose is watched while it starts, and a container that crashes is started again and again.
func TestLogGoesOnAfterTheNextStart(t *testing.T) {
	var asked []string
	runs, started := 0, make(chan bool)
	d := fakeDocker(t, func(w http.ResponseWriter, r *http.Request) {
		query := r.URL.Query()
		asked = append(asked, path.Base(r.URL.Path)+" "+query.Get("since")+" "+query.Get("tail"))
		switch path.Base(r.URL.Path) {
		case "logs":
			runs++
			if runs > 3 {
				w.WriteHeader(http.StatusNotFound)
				return
			}
			fmt.Fprintf(w, "run %d\n", runs)
		case "json":
			fmt.Fprintf(w, `{"State":{"Running":%t,"FinishedAt":"2026-01-02T03:04:%02d.5Z"}}`, runs == 2, runs)
		case "events":
			if got := query.Get("filters"); got != `{"container":["web"],"event":["start"]}` {
				t.Errorf("waits for %s", got)
			}
			w.(http.Flusher).Flush()
			<-started
			fmt.Fprint(w, `{"Type":"container"}`)
		}
	})
	go func() { started <- true; started <- true }()
	var out bytes.Buffer
	if err := d.log(&out, "web", 100); err == nil {
		t.Error("it goes on after the container is gone")
	}
	if got := out.String(); got != "run 1\nrun 2\nrun 3\n" {
		t.Errorf("got %q", got)
	}
	want := []string{"logs  100", "json  ", "events 1767323041.500000000 ", "logs 1767323041.500000000 all", "json  ",
		"logs 1767323042.500000000 all", "json  ", "events 1767323043.500000000 ", "logs 1767323043.500000000 all"}
	if !slices.Equal(asked, want) {
		t.Errorf("asked %q", asked)
	}
}

func TestLogsOfSeveralSayWhichCannotBeRead(t *testing.T) {
	d := fakeDocker(t, func(w http.ResponseWriter, r *http.Request) {
		switch {
		case !strings.HasSuffix(r.URL.Path, "/web/logs"):
			w.WriteHeader(http.StatusNotImplemented)
			fmt.Fprint(w, `{"message":"configured logging driver does not support reading"}`)
		case r.URL.Query().Get("tail") != "2500":
			t.Errorf("asked for %s", r.URL)
		default:
			fmt.Fprint(w, "one\ntwo")
		}
	})
	var out bytes.Buffer
	if err := logsOfSeveral(&out, []string{"web", "job"}, d.log); err == nil {
		t.Error("there is nothing wrong")
	}
	lines := strings.Split(strings.TrimSpace(out.String()), "\n")
	slices.SortStableFunc(lines, func(a, b string) int { return strings.Compare(a[:3], b[:3]) })
	why := "configured logging driver does not support reading"
	if want := []string{"job | " + why, "web | one", "web | two", "web | " + why}; !slices.Equal(lines, want) {
		t.Errorf("got %q", lines)
	}
	out.Reset()
	over := func(to io.Writer, name string, _ int) error {
		_, err := fmt.Fprint(to, "done\n")
		return err
	}
	if err := logsOfSeveral(&out, []string{"web"}, over); err != nil || out.String() != "web | done\n" {
		t.Errorf("got %q and %v from a log that is over", out.String(), err)
	}
}

func TestJoinOutputs(t *testing.T) {
	var in, out bytes.Buffer
	for i, text := range []string{"out\n", "", "err\n", strings.Repeat("x", 100_000)} {
		in.Write([]byte{byte(1 + i%2), 0, 0, 0})
		binary.Write(&in, binary.BigEndian, uint32(len(text)))
		in.WriteString(text)
	}
	if err := joinOutputs(&out, &in); err != nil {
		t.Fatal(err)
	}
	if want := "out\nerr\n" + strings.Repeat("x", 100_000); out.String() != want {
		t.Errorf("got %d bytes, want %d", out.Len(), len(want))
	}
	if err := joinOutputs(&out, strings.NewReader("\x01\x00\x00\x00\x00\x00\x00\x09half")); err == nil {
		t.Error("a piece that is cut off is no error")
	}
}

func TestAptTellsProgramsHowFarItIs(t *testing.T) {
	var log bytes.Buffer
	told := noticesOf(t, func() {
		o := &setupOutput{to: &log, code: "docker"}
		for _, piece := range []string{"Get:1 docker\ndlstat", "us:1:0.5:Retrieving\ndlstatus:1:0.9:Retrieving\n",
			"dlstatus:2:73.1:Retrieving\npmstatus:docker-ce:73.2:Installing\nSetting up docker\n"} {
			fmt.Fprint(o, piece)
		}
	})
	if want := "Get:1 docker\nSetting up docker\n"; log.String() != want {
		t.Errorf("the log has %q", log.String())
	}
	want := `{"event":"downloading","code":"docker","percent":0}
{"event":"downloading","code":"docker","percent":73}
{"event":"docker","percent":73}
`
	if told != want {
		t.Errorf("got  %s\nwant %s", told, want)
	}
}

func TestDockerIsToldWhatToDo(t *testing.T) {
	useTempHome(t)
	m := saved(t, "dev")
	for _, args := range [][]string{nil, {"yes"}, {"on", "off"}, {"watch"}, {"logs", "web"}} {
		if err := m.docker(args); err != errUsage {
			t.Errorf("%v: got %v", args, err)
		}
	}
}
