package main

import (
	"crypto/x509"
	"encoding/base64"
	"encoding/json/v2"
	"encoding/pem"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"reflect"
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
	if err := json.Unmarshal([]byte(`{"metadata":{"deletionTimestamp":"2027-01-01T00:00:00Z"},"status":{"phase":"Running"}}`), &p); err != nil {
		t.Fatal(err)
	}
	if got := p.state(); got != "Terminating" {
		t.Errorf("a pod that is being deleted is %q", got)
	}
}

func TestWhatKubernetesTellsIsKept(t *testing.T) {
	const web = `{"metadata":{"uid":"1","name":"web","namespace":"default"},"spec":{"nodeName":"a","containers":[{"name":"nginx"}]},"status":{"phase":"%s"}}`
	more, again := make(chan string), make(chan bool, 1)
	k := fakeKube(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("watch") != "1" {
			t.Errorf("asked for %s", r.URL)
		}
		switch r.URL.Path {
		case "/api/v1/pods":
			for line := range more {
				if line == "end" {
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
	more <- `{"type":"ADDED","object":` + fmt.Sprintf(web, "Pending") + `}`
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
	more <- `{"type":"MODIFIED","object":` + fmt.Sprintf(web, "Running") + `}`
	until("the pod runs", func(now inKubernetes) bool { return len(now.Pods) == 1 && now.Pods[0].State == "Running" })
	more <- "end"
	until("a part that cannot be read makes the rest worthless", func(now inKubernetes) bool { return !now.On })
	more <- `{"type":"ADDED","object":{"metadata":{"uid":"7","name":"new","namespace":"default"}}}`
	until("what was deleted meanwhile is gone", func(now inKubernetes) bool { return len(now.Pods) == 1 && now.Pods[0].Name == "new" })
	more <- `{"type":"DELETED","object":{"metadata":{"uid":"7"}}}`
	until("the pod is deleted", func(now inKubernetes) bool { return now.On && len(now.Pods) == 0 })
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
