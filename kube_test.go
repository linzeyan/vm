package main

import (
	"bytes"
	"crypto/x509"
	"encoding/base64"
	"encoding/json/v2"
	"encoding/pem"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"
)

// fakeKube is a server of Kubernetes that knows us by our certificate.
func fakeKube(t *testing.T, handle http.HandlerFunc) *kubeAPI {
	t.Helper()
	s := httptest.NewUnstartedServer(handle)
	s.StartTLS()
	t.Cleanup(s.Close)
	key, err := x509.MarshalPKCS8PrivateKey(s.TLS.Certificates[0].PrivateKey)
	if err != nil {
		t.Fatal(err)
	}
	text := func(kind string, der []byte) string {
		return base64.StdEncoding.EncodeToString(pem.EncodeToMemory(&pem.Block{Type: kind, Bytes: der}))
	}
	own := text("CERTIFICATE", s.Certificate().Raw)
	config := fmt.Sprintf("clusters:\n- cluster:\n    certificate-authority-data: %s\nusers:\n- user:\n    client-certificate-data: %s\n    client-key-data: %s\n", own, own, text("PRIVATE KEY", key))
	k, err := kubeAPIWith([]byte(config), func(network, address string) (net.Conn, error) {
		if network != "tcp" || address != kubeServer {
			t.Errorf("Kubernetes is not at %s %s", network, address)
		}
		return net.Dial("tcp", s.Listener.Addr().String())
	})
	if err != nil {
		t.Fatal(err)
	}
	return k
}

func TestPodIsInTheStateThatKubectlShows(t *testing.T) {
	for want, status := range map[string]string{
		"Pending":           `"phase":"Pending"`,
		"ContainerCreating": `"phase":"Pending","containerStatuses":[{"state":{"waiting":{"reason":"ContainerCreating"}}}]`,
		"Running":           `"phase":"Running","containerStatuses":[{"ready":true,"state":{"running":{}}}]`,
		"CrashLoopBackOff":  `"phase":"Running","containerStatuses":[{"state":{"running":{}}},{"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]`,
		"Completed":         `"phase":"Succeeded","containerStatuses":[{"state":{"terminated":{"reason":"Completed"}}}]`,
		"Evicted":           `"phase":"Failed","reason":"Evicted"`,
		"Initializing":      `"phase":"Pending","initContainerStatuses":[{"state":{"running":{}}}],"containerStatuses":[{"state":{"waiting":{"reason":"PodInitializing"}}}]`,
		"ErrImagePull":      `"phase":"Pending","initContainerStatuses":[{"state":{"terminated":{"exitCode":0}}},{"state":{"waiting":{"reason":"ErrImagePull"}}}]`,
	} {
		var p kubePod
		if err := json.Unmarshal([]byte(`{"status":{`+status+`}}`), &p); err != nil {
			t.Fatal(err)
		}
		if got := p.state(); got != want {
			t.Errorf("%s is %q, not %q", status, got, want)
		}
	}
	var p kubePod
	if err := json.Unmarshal([]byte(`{"spec":{"initContainers":[{"name":"proxy","restartPolicy":"Always"}]},"status":{"phase":"Running","initContainerStatuses":[{"name":"proxy","started":true,"state":{"running":{}}}]}}`), &p); err != nil {
		t.Fatal(err)
	}
	if got := p.state(); got != "Running" {
		t.Errorf("a pod with a sidecar is %q", got)
	}
	if err := json.Unmarshal([]byte(`{"metadata":{"deletionTimestamp":"2027-01-01T00:00:00Z"},"status":{"phase":"Running"}}`), &p); err != nil {
		t.Fatal(err)
	}
	if got := p.state(); got != "Terminating" {
		t.Errorf("a pod that is being deleted is %q", got)
	}
}

func TestWhatKubernetesTellsIsKept(t *testing.T) {
	t.Parallel()
	const web = `{"metadata":{"uid":"1","name":"web","namespace":"default","resourceVersion":"%s"},"spec":{"nodeName":"a","containers":[{"name":"nginx"}]},"status":{"phase":"%s"}}`
	more, again := make(chan string), make(chan bool, 1)
	var after []string // the versions that each question for the pods has
	k := fakeKube(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("watch") != "1" {
			t.Errorf("asked for %s", r.URL)
		}
		switch r.URL.Path {
		case "/api/v1/pods":
			after = append(after, r.URL.Query().Get("resourceVersion"))
			for line := range more {
				switch line {
				case "end":
					return
				case "fail":
					w.WriteHeader(http.StatusServiceUnavailable)
					return
				}
				fmt.Fprintln(w, line)
				w.(http.Flusher).Flush()
			}
		case "/api/v1/services":
			fmt.Fprintln(w, `{"type":"ADDED","object":{"metadata":{"uid":"2","name":"web","namespace":"default"},"spec":{"type":"ClusterIP","clusterIP":"10.43.0.9","ports":[{"port":443,"protocol":"TCP"},{"port":8080,"protocol":"TCP"},{"port":53,"protocol":"UDP"}]}}}`)
			fmt.Fprintln(w, `{"type":"ADDED","object":{"metadata":{"uid":"3","name":"peers","namespace":"default"},"spec":{"type":"ClusterIP","clusterIP":"None","ports":[{"port":80,"protocol":"TCP"}]}}}`)
		case "/apis/apps/v1/deployments":
			fmt.Fprintln(w, `{"type":"ADDED","object":{"metadata":{"uid":"4","name":"web","namespace":"default"},"spec":{"replicas":2,"template":{"spec":{"containers":[{"image":"nginx"}]}}},"status":{"readyReplicas":1}}}`)
		case "/apis/apps/v1/daemonsets":
			fmt.Fprintln(w, `{"type":"ADDED","object":{"metadata":{"uid":"5","name":"logs","namespace":"kube-system"},"status":{"desiredNumberScheduled":3,"numberReady":3}}}`)
		case "/api/v1/nodes":
			fmt.Fprintln(w, `{"type":"ADDED","object":{"metadata":{"uid":"6","name":"a","labels":{"node-role.kubernetes.io/control-plane":"true"}},"status":{"capacity":{"cpu":"2","memory":"3072000Ki"},"conditions":[{"type":"Ready","status":"True"}],"addresses":[{"type":"InternalIP","address":"198.19.0.1"}],"nodeInfo":{"kubeletVersion":"v1.37.4+k3s1"}}}}`)
		}
		if r.URL.Path != "/api/v1/pods" {
			w.(http.Flusher).Flush()
			<-again
		}
	})
	defer close(again)
	defer close(more)
	news := make(chan func(*kubeSeen), 100)
	for kind := range kubePaths {
		go k.follow(kind, news)
	}
	seen := newKubeSeen()
	until := func(what string, right func(now inKubernetes) bool) {
		t.Helper()
		for late := time.After(10 * time.Second); !right(seen.now()); {
			select {
			case change := <-news:
				change(seen)
			case <-late:
				t.Fatalf("%s: %+v", what, seen.now())
			}
		}
	}
	more <- `{"type":"ADDED","object":` + fmt.Sprintf(web, "5", "Pending") + `}`
	until("everything is seen", func(now inKubernetes) bool {
		return len(now.Pods) == 1 && len(now.Services) == 2 && len(now.Workloads) == 2 && len(now.Nodes) == 1
	})
	now := seen.now()
	want := []service{
		{Namespace: "default", Name: "peers", Type: "ClusterIP", Ports: []int{80}},
		{Namespace: "default", Name: "web", Type: "ClusterIP", Ports: []int{443, 8080}, Address: "web.default.k8s.localhost", ip: "10.43.0.9"},
	}
	if !reflect.DeepEqual(now.Services, want) {
		t.Errorf("services\ngot  %+v\nwant %+v", now.Services, want)
	}
	if n := now.Nodes[0]; n != (node{Name: "a", Ready: true, Server: true, Version: "v1.37.4+k3s1", Address: "198.19.0.1", CPUs: 2, MemoryMB: 3000}) {
		t.Errorf("node %+v", n)
	}
	if a, b := now.Workloads[0], now.Workloads[1]; a.Ready != 1 || a.Wanted != 2 || a.Kind != "deployment" || b.Ready != 3 || b.Wanted != 3 || b.Kind != "daemonset" {
		t.Errorf("workloads %+v", now.Workloads)
	}
	more <- `{"type":"MODIFIED","object":` + fmt.Sprintf(web, "7", "Running") + `}`
	until("the pod runs", func(now inKubernetes) bool { return len(now.Pods) == 1 && now.Pods[0].State == "Running" })
	more <- "end"
	more <- `{"type":"BOOKMARK","object":{"metadata":{"resourceVersion":"9"}}}`
	more <- "end"
	more <- `{"type":"ADDED","object":{"metadata":{"uid":"7","name":"new","namespace":"default","resourceVersion":"11"}}}`
	until("nothing is forgotten when a question ends", func(now inKubernetes) bool {
		if !now.On || len(now.Pods) == 0 {
			t.Fatalf("it is gone in between: %+v", now)
		}
		return len(now.Pods) == 2
	})
	more <- `{"type":"ERROR","object":{"kind":"Status","code":410}}`
	more <- "end"
	more <- `{"type":"ADDED","object":{"metadata":{"uid":"7","name":"new","namespace":"default","resourceVersion":"11"}}}`
	until("what was deleted meanwhile is gone", func(now inKubernetes) bool { return now.On && len(now.Pods) == 1 && now.Pods[0].Name == "new" })
	more <- "end"
	more <- "fail"
	more <- "fail"
	until("a part that cannot be read makes the rest worthless", func(now inKubernetes) bool { return !now.On })
	more <- `{"type":"ADDED","object":{"metadata":{"uid":"7","name":"new","namespace":"default","resourceVersion":"11"}}}`
	until("it is there again", func(now inKubernetes) bool { return now.On && len(now.Pods) == 1 })
	more <- `{"type":"DELETED","object":{"metadata":{"uid":"7","resourceVersion":"12"}}}`
	until("the pod is deleted", func(now inKubernetes) bool { return now.On && len(now.Pods) == 0 })
	if want := []string{"", "7", "9", "", "11", "", ""}; !slices.Equal(after, want) {
		t.Errorf("asked for the news after %q, not %q", after, want)
	}
}

func TestLogOfAPodIsNotRepeated(t *testing.T) {
	t.Parallel()
	pods := []string{
		`{"phase":"Pending","containerStatuses":[{"name":"web","state":{"waiting":{"reason":"ContainerCreating"}}}]}`,
		`{"phase":"Running","containerStatuses":[{"name":"web","containerID":"a","state":{"running":{}}}]}`,
		`{"phase":"Running","containerStatuses":[{"name":"web","containerID":"a","state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}`,
		`{"phase":"Running","containerStatuses":[{"name":"web","containerID":"b","state":{"running":{}}}]}`,
		`{"phase":"Running","containerStatuses":[{"name":"web","containerID":"b","state":{"running":{}}}]}`,
		`{"phase":"Succeeded","containerStatuses":[{"name":"web","containerID":"b","state":{"terminated":{"reason":"Completed"}}}]}`,
	}
	var asked []string
	broken := false
	k := fakeKube(t, func(w http.ResponseWriter, r *http.Request) {
		switch query := r.URL.Query(); r.URL.Path {
		case "/api/v1/namespaces/default/pods/web-1":
			if len(pods) == 0 {
				t.Error("it goes on after the end of the pod")
				w.WriteHeader(http.StatusNotFound)
				return
			}
			fmt.Fprintf(w, `{"spec":{"containers":[{"name":"web"}]},"status":%s}`, pods[0])
			pods = pods[1:]
		case "/api/v1/namespaces/default/pods/web-1/log":
			if broken {
				w.WriteHeader(http.StatusInternalServerError)
				fmt.Fprint(w, `{"message":"no route to host"}`)
				return
			}
			since := query.Get("sinceTime")
			if at, err := time.Parse(time.RFC3339, since); err == nil && time.Since(at).Abs() < 10*time.Second {
				since = "just now"
			}
			asked = append(asked, query.Get("container")+query.Get("tailLines")+since)
			fmt.Fprintf(w, "log %d\n", len(asked))
		default:
			t.Errorf("asked for %s", r.URL)
		}
	})
	var out bytes.Buffer
	if err := k.log(&out, "default", "web-1", "web", 100); err != nil {
		t.Fatal(err)
	}
	if want := []string{"web100", "web", "webjust now"}; !slices.Equal(asked, want) || out.String() != "log 1\nlog 2\nlog 3\n" {
		t.Errorf("asked for %q and got %q", asked, out.String())
	}
	pods = []string{`{"phase":"Running"}`}
	if err := k.log(&out, "default", "web-1", "db", 100); err == nil {
		t.Error("a container that is not there has a log")
	}
	pods, broken = slices.Repeat([]string{`{"phase":"Running","containerStatuses":[{"name":"web","containerID":"a","state":{"running":{}}}]}`}, 5), true
	if err := k.log(&out, "default", "web-1", "web", 100); err == nil || err.Error() != "no route to host" {
		t.Errorf("got %v from a node that is off", err)
	}
}

func TestNodeIsForgottenWithItsPassword(t *testing.T) {
	status := map[string]int{
		"/api/v1/nodes/kube-2": http.StatusNotFound,
		"/api/v1/namespaces/kube-system/secrets/kube-2.node-password.k3s": http.StatusOK,
	}
	var asked []string
	starting := true
	k := fakeKube(t, func(w http.ResponseWriter, r *http.Request) {
		asked = append(asked, r.Method+" "+r.URL.Path)
		if starting {
			starting = false
			panic(http.ErrAbortHandler)
		}
		w.WriteHeader(status[r.URL.Path])
		fmt.Fprint(w, `{"message":"why"}`)
	})
	if err := k.forgetNode("kube-2", time.Minute); err != nil {
		t.Fatal(err)
	}
	want := []string{"DELETE /api/v1/nodes/kube-2", "DELETE /api/v1/nodes/kube-2", "DELETE /api/v1/namespaces/kube-system/secrets/kube-2.node-password.k3s"}
	if !slices.Equal(asked, want) {
		t.Errorf("asked for %q", asked)
	}
	status["/api/v1/nodes/kube-2"] = http.StatusForbidden
	if err := k.forgetNode("kube-2", 0); err == nil || err.Error() != "why" {
		t.Errorf("got %v", err)
	}
}

// On Alpine the agent runs at once, but may end again and again without ever becoming a node.
func TestNodeCountsOnlyWhenItTakesPods(t *testing.T) {
	status := func(ready string) string {
		return `{"metadata":{"name":"kube-2"},"status":{"conditions":[{"type":"Ready","status":"` + ready + `"}]}}`
	}
	answers := []string{"", status("False"), status("True"), status("False")}
	k := fakeKube(t, func(w http.ResponseWriter, r *http.Request) {
		answer := answers[0]
		if len(answers) > 1 {
			answers = answers[1:]
		}
		if r.URL.Path != "/api/v1/nodes/kube-2" || answer == "" {
			w.WriteHeader(http.StatusNotFound)
			answer = `{"message":"not found"}`
		}
		fmt.Fprint(w, answer)
	})
	if err := k.waitForNode("kube-2", time.Minute); err != nil || len(answers) != 1 {
		t.Errorf("%d answers are left: %v", len(answers), err)
	}
	if err := k.waitForNode("kube-2", 0); err == nil || err.Error() != "it is not ready" {
		t.Errorf("got %v", err)
	}
	if err := k.waitForNode("kube-3", 0); err == nil || err.Error() != "not found" {
		t.Errorf("got %v", err)
	}
}

func TestServerOfAClusterStaysWhereItIs(t *testing.T) {
	small := &Machine{Name: "small", CPUs: 1, MemoryMB: 3072, Node: 1}
	big := &Machine{Name: "big", CPUs: 2, MemoryMB: 2048, Node: 2}
	same := &Machine{Name: "same", CPUs: 2, MemoryMB: 2048, Node: 3}
	if s := serverOf([]*Machine{small, big, same}); s != big {
		t.Errorf("the server goes to %s", s.Name)
	}
	small.Kubernetes = true
	if s := serverOf([]*Machine{small, big, same}); s != small {
		t.Errorf("the server moves to %s", s.Name)
	}
	if n := freeNode([]*Machine{small, same, {Name: "alone"}}); n != 2 {
		t.Errorf("the next number is %d", n)
	}
}

func TestKubernetesIsToldWhatToDo(t *testing.T) {
	useTempHome(t)
	m := saved(t, "dev")
	for _, args := range [][]string{
		nil, {"yes"}, {"on", "off"}, {"watch"}, {"kinds"}, {"list", "nodes"}, {"off", "--nodes", "3"}, {"on", "--nodes"}, {"on", "--yes"}, {"load"},
	} {
		if err := m.kubernetes(args); err != errUsage {
			t.Errorf("%v: got %v", args, err)
		}
	}
	if err := m.kubernetes([]string{"load", "busybox"}); err == nil || !strings.Contains(err.Error(), "dev has no such nodes") {
		t.Errorf("load without nodes: %v", err)
	}
	m.KubernetesInstalled, m.KubernetesNodes = true, 3
	for args, want := range map[string]string{
		"on --nodes 11": "a machine has room for 1 to 10 nodes",
		"on --nodes 2":  "the Kubernetes of dev has 3 nodes, delete it first: vm kubernetes dev rm",
		"on --nodes 1":  "the Kubernetes of dev has 3 nodes, delete it first: vm kubernetes dev rm",
	} {
		if err := m.kubernetes(strings.Fields(args)); err == nil || err.Error() != want {
			t.Errorf("%s: got %v", args, err)
		}
	}
	// k3s in the machine would take the files and the port of the one in the containers.
	if err := m.canJoin("kube"); err == nil {
		t.Error("it can join a cluster")
	}
}
