package main

import (
	"bufio"
	"bytes"
	"cmp"
	"context"
	_ "embed"
	"encoding/binary"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"net/url"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"golang.org/x/crypto/ssh"

	"vm/interop"
)

var (
	//go:embed common.sh
	commonScript string
	//go:embed docker.sh
	dockerScript string
)

const dockerSocket = "/run/docker.sock"

func (m *Machine) docker(args []string) error {
	switch {
	case len(args) == 1 && (args[0] == "on" || args[0] == "off"):
		return m.switchDocker(args[0])
	case asJSON && len(args) == 1 && args[0] == "watch":
		return m.watchDocker()
	case asJSON && len(args) >= 2 && args[0] == "logs":
		return m.containerLogs(args[1:])
	case asJSON && len(args) == 3 && args[0] == "files":
		return m.containerFiles(args[1], args[2])
	case asJSON && len(args) == 2 && args[0] == "pull":
		return m.pullImage(args[1])
	}
	return errUsage
}

// switchDocker starts the machine if it is off.
func (m *Machine) switchDocker(to string) error {
	if to == "off" && m.Kubernetes && m.Cluster == "" {
		if err := m.switchKubernetes("off", 0); err != nil {
			return err
		}
	}
	client, err := m.start()
	if err != nil {
		return err
	}
	defer client.Close()
	log, err := os.Create(m.path("docker.log"))
	if err != nil {
		return err
	}
	defer log.Close()
	if to == "on" {
		tellSetup("docker", "Docker", m.Name, m.Docker || m.DockerInstalled)
	}
	output := &setupOutput{to: log, code: "docker"}
	if !asJSON {
		output.to = io.MultiWriter(os.Stdout, log)
	}
	command := fmt.Sprintf("sudo bash -c %s docker %s %s 2>&1", quote(commonScript+dockerScript), to, m.User)
	code, err := m.shell(client, command, nil, output)
	if err == nil && code != 0 {
		err = fmt.Errorf("exit code %d", code)
	}
	if err != nil {
		return problemf("docker", "switching Docker %s failed: %w\nOutput: %s", to, err, log.Name())
	}

	if err := m.change(func() { m.Docker, m.DockerInstalled = to == "on", true }); err != nil {
		return err
	}
	if m.Docker {
		tell("done", "docker works in shells that you open from now on: vm shell %s docker run hello-world", m.Name)
	}
	return nil
}

func tellSetup(event, name, machine string, installed bool) {
	if installed {
		notice{Event: event, Code: "start", Text: fmt.Sprintf("starting %s in %s", name, machine)}.tell()
	} else {
		tell(event, "setting up %s in %s", name, machine)
	}
}

// setupOutput passes on the lines that are for people, and tells programs how far apt or our script is.
type setupOutput struct {
	to   io.Writer
	code string // what is being set up
	rest []byte
	last notice
}

var setupStatus = regexp.MustCompile(`^(dl|pm)status:[^:]*:([0-9]+)`)

func (o *setupOutput) Write(b []byte) (int, error) {
	o.rest = append(o.rest, b...)
	for {
		end := bytes.IndexByte(o.rest, '\n') + 1
		if end == 0 {
			return len(b), nil
		}
		status := setupStatus.FindSubmatch(o.rest[:end])
		if status == nil {
			if _, err := o.to.Write(o.rest[:end]); err != nil {
				return 0, err
			}
		} else if asJSON {
			o.tell(string(status[1]), string(status[2]))
		}
		o.rest = o.rest[end:]
	}
}

func (o *setupOutput) tell(part, number string) {
	percent, _ := strconv.ParseInt(number, 10, 64)
	now := notice{Event: o.code, Percent: &percent}
	if part == "dl" {
		now = notice{Event: "downloading", Code: o.code, Percent: &percent}
	}
	if o.last.Percent == nil || o.last.Event != now.Event || *o.last.Percent != percent {
		now.send()
		o.last = now
	}
}

// inDocker is what "vm --json docker NAME watch" prints.
type inDocker struct {
	On         bool          `json:"on"` // whether Docker answers
	Containers []container   `json:"containers"`
	Images     []dockerImage `json:"images"`
	Volumes    []volume      `json:"volumes"`
	Networks   []network     `json:"networks"`
}

type container struct {
	ID       string   `json:"id"`
	Name     string   `json:"name"`
	Project  string   `json:"project"` // of Compose, and what the container is there
	Service  string   `json:"service"`
	Pod      string   `json:"pod"`  // of Kubernetes: its namespace, the pod and what the container is there, with / between them
	Node     bool     `json:"node"` // whether it is a node of the Kubernetes of this machine
	Image    string   `json:"image"`
	ImageID  string   `json:"imageID"`
	Created  int64    `json:"created"` // Unix time
	State    string   `json:"state"`   // as Docker calls it: running, exited, created, paused, restarting, removing or dead
	Exit     int      `json:"exitCode"`
	Load     int      `json:"load"` // of all CPUs of the machine together, in percent
	HeldMB   int      `json:"heldMB"`
	Ports    []int    `json:"ports"` // of the machine, that lead to the container
	Volumes  []string `json:"volumes"`
	Networks []string `json:"networks"`
	Address  string   `json:"address"` // in a browser on Windows, for example web.localhost, "" if it seems to have no web page

	ip      string
	webPort int
}

type dockerImage struct {
	ID      string   `json:"id"`
	Names   []string `json:"names"`
	MB      int64    `json:"mb"`
	Created int64    `json:"created"`
}

type volume struct {
	Name    string `json:"name"`
	Project string `json:"project"`
}

type network struct {
	Name    string `json:"name"`
	Driver  string `json:"driver"`
	Subnet  string `json:"subnet"`
	Project string `json:"project"`
}

// dockerAPI is https://docs.docker.com/reference/api/engine.
type dockerAPI struct{ http.Client }

func newDockerAPI(dial func(network, address string) (net.Conn, error)) *dockerAPI {
	return &dockerAPI{http.Client{Transport: &http.Transport{
		DialContext: func(context.Context, string, string) (net.Conn, error) { return dial("unix", dockerSocket) },
	}}}
}

func (d *dockerAPI) get(path string, query url.Values) (*http.Response, error) {
	r, err := d.Get("http://docker/v1.46" + path + "?" + query.Encode())
	if err != nil || r.StatusCode == http.StatusOK {
		return r, err
	}
	defer r.Body.Close()
	var problem struct {
		Message string `json:"message"`
	}
	json.UnmarshalRead(r.Body, &problem)
	return nil, errors.New(cmp.Or(problem.Message, r.Status))
}

func (d *dockerAPI) read(path string, query url.Values, answer any) error {
	r, err := d.get(path, query)
	if err != nil {
		return err
	}
	defer r.Body.Close()
	return json.UnmarshalRead(r.Body, answer)
}

var exitCode = regexp.MustCompile(`^Exited \((\d+)\)`)

type labels map[string]string

func (l labels) project() string { return l["com.docker.compose.project"] }

func (l labels) pod() string {
	const of = "io.kubernetes."
	switch l[of+"container.name"] {
	case "", "POD":
		return l[of+"container.name"]
	}
	return l[of+"pod.namespace"] + "/" + l[of+"pod.name"] + "/" + l[of+"container.name"]
}

func (d *dockerAPI) containers() ([]container, error) {
	var answer []struct {
		ID      string `json:"Id"`
		Names   []string
		Image   string
		ImageID string
		Created int64
		State   string
		Status  string
		Labels  labels
		Ports   []struct {
			PrivatePort, PublicPort int
			Type                    string
		}
		Mounts          []struct{ Type, Name string }
		NetworkSettings struct {
			Networks map[string]struct{ IPAddress string }
		}
	}
	if err := d.read("/containers/json", url.Values{"all": {"1"}}, &answer); err != nil {
		return nil, err
	}
	all := make([]container, 0, len(answer))
	for _, a := range answer {
		if a.Labels.pod() == "POD" { // It only holds the network of the others.
			continue
		}
		c := container{
			ID: a.ID, Project: a.Labels.project(), Service: a.Labels["com.docker.compose.service"], Pod: a.Labels.pod(), Node: a.Labels["k3d.cluster"] == k3dCluster,
			Image: a.Image, ImageID: a.ImageID, Created: a.Created, State: a.State,
			Networks: slices.Sorted(maps.Keys(a.NetworkSettings.Networks)),
		}
		for _, name := range a.Names {
			// Those with another slash are names that a linked container has for it.
			if name = strings.TrimPrefix(name, "/"); !strings.Contains(name, "/") {
				c.Name = name
			}
		}
		if code := exitCode.FindStringSubmatch(a.Status); code != nil {
			c.Exit, _ = strconv.Atoi(code[1])
		}
		for _, name := range c.Networks {
			c.ip = cmp.Or(c.ip, a.NetworkSettings.Networks[name].IPAddress)
		}
		var inside []int
		for _, p := range a.Ports {
			if p.Type == "tcp" {
				inside = append(inside, p.PrivatePort)
				if p.PublicPort != 0 {
					c.Ports = append(c.Ports, p.PublicPort)
				}
			}
		}
		c.webPort = webPort(inside)
		if c.Pod == "" && !c.Node {
			c.Address = c.address()
		}
		slices.Sort(c.Ports)
		c.Ports = slices.Compact(c.Ports)
		for _, m := range a.Mounts {
			if m.Type == "volume" {
				c.Volumes = append(c.Volumes, m.Name)
			}
		}
		all = append(all, c)
	}
	slices.SortFunc(all, func(a, b container) int { return cmp.Compare(a.Name, b.Name) })
	return all, nil
}

func (d *dockerAPI) images() ([]dockerImage, error) {
	var answer []struct {
		ID          string `json:"Id"`
		RepoTags    []string
		RepoDigests []string
		Size        int64
		Created     int64
	}
	if err := d.read("/images/json", nil, &answer); err != nil {
		return nil, err
	}
	all := make([]dockerImage, len(answer))
	for i, a := range answer {
		names := slices.DeleteFunc(a.RepoTags, func(name string) bool { return name == "<none>:<none>" })
		if len(names) == 0 {
			for _, digest := range a.RepoDigests {
				name, _, _ := strings.Cut(digest, "@")
				if name != "<none>" {
					names = append(names, name)
				}
			}
		}
		slices.Sort(names)
		all[i] = dockerImage{ID: a.ID, Names: names, MB: (a.Size + 500_000) / 1_000_000, Created: a.Created}
	}
	slices.SortFunc(all, func(a, b dockerImage) int {
		return cmp.Or(cmp.Compare(strings.Join(a.Names, " "), strings.Join(b.Names, " ")), cmp.Compare(a.ID, b.ID))
	})
	return all, nil
}

func (d *dockerAPI) volumes() ([]volume, error) {
	var answer struct {
		Volumes []struct {
			Name   string
			Labels labels
		}
	}
	if err := d.read("/volumes", nil, &answer); err != nil {
		return nil, err
	}
	all := make([]volume, len(answer.Volumes))
	for i, a := range answer.Volumes {
		all[i] = volume{a.Name, a.Labels.project()}
	}
	slices.SortFunc(all, func(a, b volume) int { return cmp.Compare(a.Name, b.Name) })
	return all, nil
}

func (d *dockerAPI) networks() ([]network, error) {
	var answer []struct {
		Name, Driver string
		Labels       labels
		IPAM         struct{ Config []struct{ Subnet string } }
	}
	if err := d.read("/networks", nil, &answer); err != nil {
		return nil, err
	}
	all := make([]network, len(answer))
	for i, a := range answer {
		all[i] = network{Name: a.Name, Driver: a.Driver, Project: a.Labels.project()}
		if len(a.IPAM.Config) > 0 {
			all[i].Subnet = a.IPAM.Config[0].Subnet
		}
	}
	slices.SortFunc(all, func(a, b network) int { return cmp.Compare(a.Name, b.Name) })
	return all, nil
}

// look reads again what the news are about: a type of an event of Docker, "" for all of them.
func (now *inDocker) look(d *dockerAPI, news map[string]bool) (err error) {
	about := func(kind string) bool { return err == nil && (news[""] || news[kind]) }
	if about("container") || about("network") {
		now.Containers, err = d.containers()
	}
	if about("image") {
		now.Images, err = d.images()
	}
	if about("volume") {
		now.Volumes, err = d.volumes()
	}
	if about("network") {
		now.Networks, err = d.networks()
	}
	return err
}

// goneNews is that Docker does not answer.
const goneNews = "gone"

// follow tells what may be different, as look wants to know it.
func (d *dockerAPI) follow(news chan<- string) {
	filters := `{"event":["create","start","die","destroy","rename","pause","unpause","connect","disconnect","remove",
		"pull","load","import","tag","untag","delete"]}`
	for ; ; time.Sleep(time.Second) {
		// Since then, so that nothing is missed: Docker answers before it listens.
		r, err := d.get("/events", url.Values{"filters": {filters}, "since": {"1"}})
		if err == nil {
			news <- ""
			for events := jsontext.NewDecoder(r.Body); ; {
				var event struct{ Type string }
				if json.UnmarshalDecode(events, &event) != nil {
					break
				}
				news <- event.Type
			}
			r.Body.Close()
		}
		news <- goneNews
	}
}

// reportContainers answers every line with the seconds since the start, the number of CPUs, and for each running container
// its cgroup, the microseconds that it worked and the bytes that it holds, as "docker stats" counts them.
const reportContainers = `cpus=$(nproc); while read -r _; do awk -v cpus="$cpus" 'BEGIN {
	getline <"/proc/uptime"; printf "%s %s", $1, cpus
	for (i = 1; i < ARGC; i++) {
		used = held = ""
		f = ARGV[i] "/cpu.stat"; while ((getline <f) > 0) if ($1 == "usage_usec") used = $2; close(f)
		f = ARGV[i] "/memory.current"; if ((getline <f) > 0) held = $1; close(f)
		f = ARGV[i] "/memory.stat"; while ((getline <f) > 0) if ($1 == "inactive_file") held -= $2; close(f)
		if (used != "" && held != "") printf " %s %s %.0f", ARGV[i], used, held
	}
	print ""
}' /sys/fs/cgroup/system.slice/docker-*.scope /sys/fs/cgroup/docker/* /sys/fs/cgroup/kubepods*/*/* /sys/fs/cgroup/kubepods*/*/*/*; done`

type meter struct {
	at    float64            // in seconds
	works map[string]float64 // in seconds, by container
}

var cgroupOfContainer = regexp.MustCompile(`[-/]([0-9a-f]{64})(?:\.scope)?$`)

// measure adds what the running containers use. The load is from the last report to this one.
func (u *meter) measure(report string, all []container) error {
	words := strings.Fields(report)
	if len(words) < 2 {
		return fmt.Errorf("the machine reports %q", report)
	}
	last := *u
	u.at, _ = strconv.ParseFloat(words[0], 64)
	cpus, _ := strconv.ParseFloat(words[1], 64)
	u.works = map[string]float64{}
	held := map[string]int{}
	for c := range slices.Chunk(words[2:], 3) {
		if id := cgroupOfContainer.FindStringSubmatch(c[0]); id != nil && len(c) == 3 {
			worked, _ := strconv.ParseFloat(c[1], 64)
			bytes, _ := strconv.Atoi(c[2])
			u.works[id[1]], held[id[1]] = worked/1e6, (bytes+1<<20-1)>>20
		}
	}
	for i := range all {
		c := &all[i]
		c.HeldMB, c.Load = held[c.ID], 0
		if before, ok := last.works[c.ID]; ok && u.at > last.at {
			c.Load = max(0, min(100, int((u.works[c.ID]-before)/(u.at-last.at)/max(cpus, 1)*100+0.5)))
		}
	}
	return nil
}

// gather adds to the first news what came since. All that was before Docker was gone does not matter.
func gather(first string, news <-chan string) map[string]bool {
	kinds := map[string]bool{first: true}
	for {
		select {
		case kind := <-news:
			if kind == goneNews {
				clear(kinds)
			}
			kinds[kind] = true
		default:
			return kinds
		}
	}
}

func (m *Machine) loginIfOn() (*ssh.Client, error) {
	if !m.running() {
		return nil, problemf("off", "%s is off", m.Name)
	}
	return m.waitForLogin()
}

// endWithInput is for programs that want news until they close our input.
func endWithInput() {
	go func() {
		io.Copy(io.Discard, os.Stdin)
		os.Exit(0)
	}()
}

// watchDocker prints what Docker has on one line, each time something is different.
func (m *Machine) watchDocker() error {
	endWithInput()
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	report, err := ask(client, reportContainers)
	if err != nil {
		return err
	}
	docker, news := newDockerAPI(client.Dial), make(chan string, 1000)
	go docker.follow(news)

	var last []byte
	var now inDocker
	var used meter
	for tick := time.Tick(2 * time.Second); ; {
		select {
		case first := <-news:
			kinds := gather(first, news)
			if !kinds[""] && kinds[goneNews] {
				now = inDocker{}
			} else if now.look(docker, kinds) != nil {
				now = inDocker{}
				time.AfterFunc(time.Second, func() { news <- "" })
			} else {
				now.On = true
			}
		case <-tick:
		}
		answer, err := report("")
		if err != nil {
			return problemf("lost", "lost the connection to %s: %w", m.Name, err)
		}
		if err := used.measure(answer, now.Containers); err != nil {
			return err
		}
		line, err := json.Marshal(now)
		if err != nil {
			return err
		}
		if bytes.Equal(line, last) {
			continue
		}
		if _, err := fmt.Printf("%s\n", line); err != nil {
			return err
		}
		last = line
	}
}

// containerLogs prints the end of what containers wrote, and goes on until our input ends.
func (m *Machine) containerLogs(names []string) error {
	endWithInput()
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	docker := newDockerAPI(client.Dial)
	if len(names) == 1 {
		return docker.log(os.Stdout, names[0], longestLog)
	}
	return logsOfSeveral(os.Stdout, names, docker.log)
}

const longestLog = 5000

// logsOfSeveral begins each line with the name of its container, also the one that says why no more come.
func logsOfSeveral(to io.Writer, names []string, follow func(to io.Writer, name string, lines int) error) error {
	var writing sync.Mutex
	var all sync.WaitGroup
	problems := make([]error, len(names))
	for i, name := range names {
		all.Go(func() {
			lines, log := io.Pipe()
			go func() { log.CloseWithError(follow(log, name, max(100, longestLog/len(names)))) }()
			write := func(line []byte) {
				writing.Lock()
				defer writing.Unlock()
				fmt.Fprintf(to, "%s | %s\n", name, bytes.TrimSuffix(line, []byte("\n")))
			}
			for from := bufio.NewReader(lines); ; {
				line, err := from.ReadBytes('\n')
				if len(line) > 0 {
					write(line)
				}
				if errors.Is(err, io.EOF) {
					return
				}
				if err != nil {
					problems[i] = err
					write([]byte(err.Error()))
					return
				}
			}
		})
	}
	all.Wait()
	return errors.Join(problems...)
}

// log prints the end of what a container wrote, and all that it writes from then on, also after it is started again.
func (d *dockerAPI) log(to io.Writer, container string, lines int) error {
	about := "/containers/" + url.PathEscape(container)
	query := url.Values{"follow": {"1"}, "stdout": {"1"}, "stderr": {"1"}, "tail": {strconv.Itoa(lines)}}
	for ; ; time.Sleep(200 * time.Millisecond) {
		if err := d.logOnce(to, about+"/logs", query); err != nil {
			return err
		}
		var its struct {
			State struct {
				Running    bool
				FinishedAt time.Time
			}
		}
		if err := d.read(about+"/json", nil, &its); err != nil {
			return err
		}
		ended := its.State.FinishedAt
		since := fmt.Sprintf("%d.%09d", max(1, ended.Unix()), ended.Nanosecond())
		if !its.State.Running {
			if err := d.waitForStart(container, since); err != nil {
				return err
			}
		}
		query.Set("tail", "all")
		query.Set("since", since)
	}
}

func (d *dockerAPI) logOnce(to io.Writer, path string, query url.Values) error {
	r, err := d.get(path, query)
	if err != nil {
		return err
	}
	defer r.Body.Close()
	if r.Header.Get("Content-Type") == "application/vnd.docker.multiplexed-stream" {
		return joinOutputs(to, r.Body)
	}
	_, err = io.Copy(to, r.Body)
	return err
}

func (d *dockerAPI) waitForStart(container, since string) error {
	type starts struct {
		Container []string `json:"container"`
		Event     []string `json:"event"`
	}
	filters, err := json.Marshal(starts{[]string{container}, []string{"start"}})
	if err != nil {
		return err
	}
	r, err := d.get("/events", url.Values{"filters": {string(filters)}, "since": {since}})
	if err != nil {
		return err
	}
	defer r.Body.Close()
	_, err = jsontext.NewDecoder(r.Body).ReadValue()
	return err
}

// containerFiles prints what is at a path in a container that runs, also if it has no shell.
func (m *Machine) containerFiles(name, path string) error {
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	var its struct{ State struct{ Pid int } }
	if err := newDockerAPI(client.Dial).read("/containers/"+url.PathEscape(name)+"/json", nil, &its); err != nil {
		return err
	}
	if its.State.Pid == 0 {
		return problemf("off", "%s is not running", name)
	}
	var problems bytes.Buffer
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	s.Stdout, s.Stderr = os.Stdout, &problems
	err = s.Run(fmt.Sprintf("sudo %s %s %d %s", installedVMRun(), interop.ShowFiles, its.State.Pid, quote(path)))
	if err != nil {
		return errors.New(cmp.Or(strings.TrimPrefix(strings.TrimSpace(problems.String()), "vm: "), err.Error()))
	}
	return nil
}

// pullImage lets the docker command do it, which has the logins of the user, and tells programs how far it is.
func (m *Machine) pullImage(name string) error {
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	return pull(client, name)
}

// pull has a terminal: only there Docker tells how many bytes of each layer it has.
func pull(client *ssh.Client, name string) error {
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	out, err := s.StdoutPipe()
	if err != nil {
		return err
	}
	if err := s.RequestPty("xterm", 500, 200, nil); err != nil {
		return err
	}
	if err := s.Start("docker pull -- " + quote(name)); err != nil {
		return err
	}
	notice{Event: "pulling", Code: name, Text: "downloading " + name}.tell()
	last := followPull(out, name)
	if err := s.Wait(); err != nil {
		return errors.New(cmp.Or(last, err.Error()))
	}
	return nil
}

var (
	terminalCode = regexp.MustCompile(`\x1b\[[0-9;?]*[A-Za-z]`)
	layerStep    = regexp.MustCompile(`^([0-9a-f]{12}): (.*?)(?: +\[.*\] +([0-9.]+)([kMG]?)B/([0-9.]+)([kMG]?)B)?$`)
)

// followPull reads what "docker pull" says of each layer: "3a9b…: Downloading [==>   ]  1.049MB/4.19MB". It returns the last
// line that is about something else.
func followPull(from io.Reader, name string) (last string) {
	type layer struct {
		has, all float64
		done     bool
	}
	layers := map[string]layer{}
	told := int64(-1)
	lines := bufio.NewScanner(from)
	lines.Split(func(data []byte, atEnd bool) (int, []byte, error) {
		if end := bytes.IndexAny(data, "\r\n"); end >= 0 {
			return end + 1, data[:end], nil
		}
		if atEnd && len(data) > 0 {
			return len(data), data, nil
		}
		return 0, nil, nil
	})
	for lines.Scan() {
		line := strings.TrimSpace(terminalCode.ReplaceAllString(lines.Text(), ""))
		step := layerStep.FindStringSubmatch(line)
		if step == nil {
			last = cmp.Or(line, last)
			continue
		}
		its := layers[step[1]]
		switch what := step[2]; {
		case what == "Downloading" && step[5] != "":
			its = layer{has: inBytes(step[3], step[4]), all: inBytes(step[5], step[6])}
		case what != "Pulling fs layer" && what != "Waiting" && what != "Downloading" && what != "Retrying":
			its.has, its.done = its.all, true
		}
		layers[step[1]] = its
		var has, all, known, waiting float64
		for _, its := range layers {
			switch {
			case its.all > 0:
				has, all, known = has+its.has, all+its.all, known+1
			case !its.done:
				waiting++
			}
		}
		if known == 0 || waiting > 0 && has == all || !asJSON {
			continue
		}
		// How long the others are is told when they begin. Until then they count like one of these.
		if percent := int64(has * 100 / (all * (1 + waiting/known))); percent > told {
			notice{Event: "pulling", Code: name, Percent: &percent}.send()
			told = percent
		}
	}
	return last
}

func inBytes(number, unit string) float64 {
	n, _ := strconv.ParseFloat(number, 64)
	return n * map[string]float64{"": 1, "k": 1e3, "M": 1e6, "G": 1e9}[unit]
}

// joinOutputs takes away the 8 bytes before each piece: which output it is from, and how long it is.
func joinOutputs(to io.Writer, from io.Reader) error {
	in, out := bufio.NewReader(from), bufio.NewWriter(to)
	defer out.Flush()
	for {
		var head struct {
			Output [4]byte
			Length uint32
		}
		if err := binary.Read(in, binary.BigEndian, &head); err != nil {
			if err == io.EOF {
				return nil
			}
			return err
		}
		if _, err := io.CopyN(out, in, int64(head.Length)); err != nil {
			return err
		}
		if in.Buffered() == 0 {
			if err := out.Flush(); err != nil {
				return err
			}
		}
	}
}
