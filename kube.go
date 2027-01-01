package main

import (
	"bytes"
	"cmp"
	"context"
	"crypto/tls"
	"crypto/x509"
	_ "embed"
	"encoding/base64"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"golang.org/x/crypto/ssh"
)

var (
	//go:embed kube.sh
	kubeScript string
	//go:embed k3d.sh
	k3dScript string
)

const kubeServer = "127.0.0.1:6443"

const (
	roleServer = "server"
	roleAgent  = "agent"
	kubeAlone  = "docker: true\n" + ofServer
	ofServer   = `disable: [traefik, gateway-api-crd, metrics-server]
write-kubeconfig-mode: "0644"`
)

// A cluster in containers is called k3dCluster by k3d.
const (
	k3dCluster      = "vm"
	k3dServer       = "k3d-vm-server-0"
	mostNodesInside = 10
	routeToServices = `sudo ip route replace 10.43.0.0/16 via "$(sudo docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' ` + k3dServer + `)"`
)

func (m *Machine) kubernetes(args []string) error {
	switch {
	case asJSON && len(args) == 1 && args[0] == "watch":
		return m.watchKubernetes()
	case asJSON && len(args) == 1 && args[0] == "kinds":
		return m.watchKinds()
	case asJSON && len(args) == 2 && args[0] == "list":
		return m.watchObjects(args[1])
	case asJSON && len(args) >= 3 && args[0] == "logs":
		return m.podLogs(args[1], args[2], args[3:])
	case len(args) >= 2 && args[0] == "load":
		return m.loadImages(args[1:])
	case len(args) == 0:
		return errUsage
	}
	nodes := 0
	flags := flag.NewFlagSet("", flag.ContinueOnError)
	flags.SetOutput(io.Discard)
	yes := flags.Bool("yes", false, "")
	flags.IntVar(&nodes, "nodes", 0, "")
	switch {
	case flags.Parse(args[1:]) != nil || flags.NArg() > 0 || nodes != 0 && args[0] != "on" || *yes && args[0] != "rm":
		return errUsage
	case nodes < 0 || nodes > mostNodesInside:
		return fmt.Errorf("a machine has room for 1 to %d nodes", mostNodesInside)
	case args[0] == "on" || args[0] == "off":
		return m.switchKubernetes(args[0], nodes)
	case args[0] != "rm":
		return errUsage
	case !*yes && !confirm(fmt.Sprintf("Delete the Kubernetes of %s and everything in it?", m.Name)):
		return errors.New("nothing deleted")
	}
	return m.switchKubernetes("remove", 0)
}

// switchKubernetes is for a machine alone. With one node its Kubernetes has the images and containers of its Docker,
// with more each node is a container. 0 leaves the number as it is.
func (m *Machine) switchKubernetes(to string, nodes int) error {
	if m.Cluster != "" {
		return fmt.Errorf("%s belongs to the cluster %s, use: vm cluster %s start|stop|rm", m.Name, m.Cluster, m.Cluster)
	}
	installed := m.Kubernetes || m.KubernetesInstalled
	before := max(m.KubernetesNodes, 1)
	if nodes = cmp.Or(nodes, before); installed && nodes != before {
		return fmt.Errorf("the Kubernetes of %s has %d nodes, delete it first: vm kubernetes %s rm", m.Name, before, m.Name)
	}
	if !m.Docker && (to == "on" || before > 1) {
		if err := m.switchDocker("on"); err != nil {
			return err
		}
	}
	client, err := m.start()
	if err != nil {
		return err
	}
	defer client.Close()
	switch {
	case to == "on":
		tellSetup("kubernetes", "Kubernetes", m.Name, installed)
		if before > 1 && nodes == 1 { // It was begun, but never finished.
			if err := m.runKubeScript(client, k3dScript, "remove"); err != nil {
				return err
			}
		}
		err := m.change(func() {
			if m.KubernetesNodes = nodes; nodes == 1 {
				m.KubernetesNodes = 0
			}
		})
		if err != nil {
			return err
		}
	case m.Kubernetes && before == 1 && to == "remove":
		if err := m.runKubeScript(client, ofK3s(roleServer, kubeAlone), "off"); err != nil {
			return err
		}
	}
	script := ofK3s(roleServer, kubeAlone)
	if nodes > 1 {
		script = fmt.Sprintf("nodes=%d\n%s", nodes, k3dScript)
	}
	if nodes > 1 && to == "on" && !installed {
		if err := m.runKubeScript(client, script, "get"); err != nil {
			return err
		}
		images, err := output(client, "cat /etc/rancher/k3d-images")
		if err != nil {
			return err
		}
		for _, image := range strings.Fields(images) {
			if _, err := output(client, "docker image inspect "+quote(image)); err == nil {
				continue
			}
			if err := pull(client, image); err != nil {
				return err
			}
		}
		tellSetup("kubernetes", "Kubernetes", m.Name, true)
	}
	if err := m.runKubeScript(client, script, to); err != nil {
		return err
	}
	return m.change(func() {
		m.Kubernetes, m.KubernetesInstalled = to == "on", to != "remove"
		if to == "remove" {
			m.KubernetesNodes = 0
		}
	})
}

// loadImages gives the nodes images of Docker.
func (m *Machine) loadImages(names []string) error {
	if m.KubernetesNodes == 0 {
		return fmt.Errorf("only the nodes of a Kubernetes with --nodes have images of their own, %s has no such nodes", m.Name)
	}
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	var images strings.Builder
	for _, name := range names {
		images.WriteString(" " + quote(name))
	}
	for i := range m.KubernetesNodes {
		node := k3dServer
		if i > 0 {
			node = fmt.Sprintf("k3d-%s-agent-%d", k3dCluster, i-1)
		}
		tell("loading", "loading into %s", node)
		var said bytes.Buffer
		command := fmt.Sprintf("set -o pipefail; docker save%s | docker exec -i %s ctr -n k8s.io images import -", images.String(), node)
		code, err := m.shell(client, fmt.Sprintf("bash -c %s 2>&1", quote(command)), nil, &said)
		if err != nil {
			return err
		}
		if code != 0 {
			problem := regexp.MustCompile("(?m)^(Error|ctr: ).*").FindString(said.String())
			return errors.New(cmp.Or(problem, strings.TrimSpace(said.String())))
		}
	}
	return nil
}

// ofK3s is the script that sets k3s up in the machine itself.
func ofK3s(role, config string) string {
	return fmt.Sprintf("role=%s\nconfig=%s\n%s", role, quote(config), kubeScript)
}

// change saves what f does to the settings.
func (m *Machine) change(f func()) error {
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	defer unlock()
	f()
	return m.save()
}

// kubePatience is how long k3s may take to start or to join.
func (m *Machine) kubePatience() time.Duration {
	if m.emulated() {
		return 30 * time.Minute
	}
	return 10 * time.Minute
}

func (m *Machine) runKubeScript(client *ssh.Client, script, what string) error {
	log, err := os.Create(m.path("kubernetes.log"))
	if err != nil {
		return err
	}
	defer log.Close()
	output := &setupOutput{to: log, code: "kubernetes"}
	if !asJSON {
		output.to = io.MultiWriter(os.Stdout, log)
	}
	script = fmt.Sprintf("patience=%.0f\n%s%s", m.kubePatience().Seconds(), commonScript, script)
	code, err := m.shell(client, fmt.Sprintf("sudo bash -c %s kube %s %s 2>&1", quote(script), what, m.User), nil, output)
	if err == nil && code != 0 {
		err = fmt.Errorf("exit code %d", code)
	}
	if err != nil {
		return problemf("kubernetes", "switching Kubernetes %s in %s failed: %w\nOutput: %s", what, m.Name, err, log.Name())
	}
	return nil
}

// kubeAPI is https://kubernetes.io/docs/reference/kubernetes-api of the server in a machine.
type kubeAPI struct{ http.Client }

func newKubeAPI(client *ssh.Client) (*kubeAPI, error) {
	s, err := client.NewSession()
	if err != nil {
		return nil, err
	}
	defer s.Close()
	config, err := s.Output("sudo cat /etc/rancher/k3s/k3s.yaml")
	if err != nil {
		return nil, err
	}
	return kubeAPIWith(config, client.Dial)
}

func kubeAPIWith(config []byte, dial func(network, address string) (net.Conn, error)) (*kubeAPI, error) {
	read := func(name string) []byte {
		found := regexp.MustCompile(`(?m)^\s*` + name + `-data: (\S+)`).FindSubmatch(config)
		if found == nil {
			return nil
		}
		b, _ := base64.StdEncoding.DecodeString(string(found[1]))
		return b
	}
	us, err := tls.X509KeyPair(read("client-certificate"), read("client-key"))
	if err != nil {
		return nil, fmt.Errorf("k3s.yaml: %w", err)
	}
	them := x509.NewCertPool()
	them.AppendCertsFromPEM(read("certificate-authority"))
	return &kubeAPI{http.Client{Transport: &http.Transport{
		DialContext:     func(context.Context, string, string) (net.Conn, error) { return dial("tcp", kubeServer) },
		TLSClientConfig: &tls.Config{Certificates: []tls.Certificate{us}, RootCAs: them},
	}}}, nil
}

func (k *kubeAPI) get(path string, query url.Values) (*http.Response, error) {
	return k.ask(http.MethodGet, path+"?"+query.Encode())
}

func (k *kubeAPI) ask(method, path string) (*http.Response, error) {
	request, err := http.NewRequest(method, "https://"+kubeServer+path, nil)
	if err != nil {
		return nil, err
	}
	r, err := k.Do(request)
	if err != nil || r.StatusCode == http.StatusOK {
		return r, err
	}
	defer r.Body.Close()
	var problem struct {
		Message string `json:"message"`
	}
	json.UnmarshalRead(r.Body, &problem)
	err = errors.New(cmp.Or(problem.Message, r.Status))
	if r.StatusCode == http.StatusNotFound {
		err = problemf("missing", "%w", err)
	}
	return nil, err
}

// insist tries again for a while: when the computer is too busy, k3s ends and starts again.
func insist(patience time.Duration, try func() error) error {
	for begin := time.Now(); ; time.Sleep(time.Second) {
		if err := try(); err == nil || time.Since(begin) > patience {
			return err
		}
	}
}

// forgetNode makes room for another machine of this name: k3s only takes a node back that still has its old password.
func (k *kubeAPI) forgetNode(name string, patience time.Duration) error {
	return insist(patience, func() error {
		for _, path := range []string{"/api/v1/nodes/" + name, "/api/v1/namespaces/kube-system/secrets/" + name + ".node-password.k3s"} {
			r, err := k.ask(http.MethodDelete, path)
			if p, ok := errors.AsType[problem](err); ok && p.code == "missing" {
				continue
			}
			if err != nil {
				return err
			}
			r.Body.Close()
		}
		return nil
	})
}

// waitForNode returns when the node can take pods.
func (k *kubeAPI) waitForNode(name string, patience time.Duration) error {
	return insist(patience, func() error {
		r, err := k.get("/api/v1/nodes/"+name, nil)
		if err != nil {
			return err
		}
		defer r.Body.Close()
		var n kubeNode
		if err := json.UnmarshalRead(r.Body, &n); err != nil {
			return err
		}
		if !n.tell().Ready {
			return errors.New("it is not ready")
		}
		return nil
	})
}

func (k *kubeAPI) services() ([]service, error) {
	r, err := k.get(kubePaths["services"], nil)
	if err != nil {
		return nil, err
	}
	defer r.Body.Close()
	var answer struct {
		Items []kubeService `json:"items"`
	}
	if err := json.UnmarshalRead(r.Body, &answer); err != nil {
		return nil, err
	}
	all := make([]service, len(answer.Items))
	for i := range answer.Items {
		all[i] = answer.Items[i].tell()
	}
	return all, nil
}

// inKubernetes is what "vm --json kubernetes NAME watch" prints.
type inKubernetes struct {
	On        bool       `json:"on"` // whether Kubernetes answers
	Nodes     []node     `json:"nodes"`
	Workloads []workload `json:"workloads"`
	Pods      []pod      `json:"pods"`
	Services  []service  `json:"services"`
}

type node struct {
	Name     string `json:"name"`
	Ready    bool   `json:"ready"`
	Server   bool   `json:"server"`
	Version  string `json:"version"`
	Address  string `json:"address"`
	CPUs     int    `json:"cpus"`
	MemoryMB int    `json:"memoryMB"`
}

type workload struct {
	Kind      string   `json:"kind"` // deployment, statefulset or daemonset
	Namespace string   `json:"namespace"`
	Name      string   `json:"name"`
	Ready     int      `json:"ready"`
	Wanted    int      `json:"wanted"`
	Images    []string `json:"images"`
	Created   int64    `json:"created"` // Unix time
}

type pod struct {
	Namespace  string   `json:"namespace"`
	Name       string   `json:"name"`
	State      string   `json:"state"` // as kubectl calls it: Running, Pending, CrashLoopBackOff and many others
	Ready      int      `json:"ready"` // how many of its containers are
	Containers []string `json:"containers"`
	Restarts   int      `json:"restarts"`
	Node       string   `json:"node"`
	Created    int64    `json:"created"`
}

type service struct {
	Namespace string `json:"namespace"`
	Name      string `json:"name"`
	Type      string `json:"type"`
	Ports     []int  `json:"ports"`   // only TCP
	Address   string `json:"address"` // in a browser on Windows, for example web.default.k8s.localhost, "" if it seems to have no web page

	ip string
}

func (s *service) webPort() int { return webPort(s.Ports) }

const kubeNames = ".k8s" + nameSuffix

type (
	kubeMeta struct {
		UID               string            `json:"uid"`
		Name              string            `json:"name"`
		Namespace         string            `json:"namespace"`
		CreationTimestamp time.Time         `json:"creationTimestamp"`
		DeletionTimestamp time.Time         `json:"deletionTimestamp"`
		ResourceVersion   string            `json:"resourceVersion"`
		Labels            map[string]string `json:"labels"`
	}
	kubeContainer struct {
		Name          string `json:"name"`
		Image         string `json:"image"`
		RestartPolicy string `json:"restartPolicy"`
	}
	kubeContainerStatus struct {
		Name         string `json:"name"`
		ContainerID  string `json:"containerID"` // the last one, also after it has ended
		Ready        bool   `json:"ready"`
		Started      bool   `json:"started"`
		RestartCount int    `json:"restartCount"`
		State        struct {
			Running *struct{} `json:"running"`
			Waiting *struct {
				Reason string `json:"reason"`
			} `json:"waiting"`
			Terminated *struct {
				Reason   string `json:"reason"`
				ExitCode int    `json:"exitCode"`
			} `json:"terminated"`
		} `json:"state"`
	}
	kubePod struct {
		Metadata kubeMeta `json:"metadata"`
		Spec     struct {
			NodeName       string          `json:"nodeName"`
			InitContainers []kubeContainer `json:"initContainers"`
			Containers     []kubeContainer `json:"containers"`
		} `json:"spec"`
		Status struct {
			Phase                 string                `json:"phase"`
			Reason                string                `json:"reason"`
			InitContainerStatuses []kubeContainerStatus `json:"initContainerStatuses"`
			ContainerStatuses     []kubeContainerStatus `json:"containerStatuses"`
		} `json:"status"`
	}
	kubeService struct {
		Metadata kubeMeta `json:"metadata"`
		Spec     struct {
			Type      string `json:"type"`
			ClusterIP string `json:"clusterIP"`
			Ports     []struct {
				Port     int    `json:"port"`
				Protocol string `json:"protocol"`
			} `json:"ports"`
		} `json:"spec"`
	}
	kubeNode struct {
		Metadata kubeMeta `json:"metadata"`
		Status   struct {
			Capacity   map[string]string `json:"capacity"`
			Conditions []struct {
				Type   string `json:"type"`
				Status string `json:"status"`
			} `json:"conditions"`
			Addresses []struct {
				Type    string `json:"type"`
				Address string `json:"address"`
			} `json:"addresses"`
			NodeInfo struct {
				KubeletVersion string `json:"kubeletVersion"`
			} `json:"nodeInfo"`
		} `json:"status"`
	}
	kubeWorkload struct {
		Metadata kubeMeta `json:"metadata"`
		Spec     struct {
			Replicas int `json:"replicas"`
			Template struct {
				Spec struct {
					Containers []kubeContainer `json:"containers"`
				} `json:"spec"`
			} `json:"template"`
		} `json:"spec"`
		Status struct {
			ReadyReplicas          int `json:"readyReplicas"`
			NumberReady            int `json:"numberReady"`
			DesiredNumberScheduled int `json:"desiredNumberScheduled"`
		} `json:"status"`
	}
)

func (p *kubePod) state() string {
	reason := cmp.Or(p.Status.Reason, p.Status.Phase)
	if !p.Metadata.DeletionTimestamp.IsZero() {
		return "Terminating"
	}
	for _, s := range p.Status.InitContainerStatuses {
		goesOn := func(c kubeContainer) bool { return c.Name == s.Name && c.RestartPolicy == "Always" }
		switch {
		case s.Started && slices.ContainsFunc(p.Spec.InitContainers, goesOn): // It runs next to the others.
			continue
		case s.State.Terminated != nil && s.State.Terminated.ExitCode == 0:
			continue
		case s.State.Terminated != nil:
			return cmp.Or(s.State.Terminated.Reason, "Error")
		case s.State.Waiting != nil && s.State.Waiting.Reason != "PodInitializing":
			return s.State.Waiting.Reason
		}
		return "Initializing"
	}
	for _, s := range slices.Backward(p.Status.ContainerStatuses) {
		switch {
		case s.State.Waiting != nil && s.State.Waiting.Reason != "":
			reason = s.State.Waiting.Reason
		case s.State.Terminated != nil:
			reason = cmp.Or(s.State.Terminated.Reason, "Error")
		}
	}
	return reason
}

func (p *kubePod) tell() pod {
	its := pod{
		Namespace: p.Metadata.Namespace, Name: p.Metadata.Name, State: p.state(), Node: p.Spec.NodeName,
		Created: p.Metadata.CreationTimestamp.Unix(), Containers: make([]string, len(p.Spec.Containers)),
	}
	for i, c := range p.Spec.Containers {
		its.Containers[i] = c.Name
	}
	for _, s := range p.Status.ContainerStatuses {
		its.Restarts += s.RestartCount
		if s.Ready {
			its.Ready++
		}
	}
	return its
}

func (s *kubeService) tell() service {
	its := service{Namespace: s.Metadata.Namespace, Name: s.Metadata.Name, Type: s.Spec.Type}
	for _, p := range s.Spec.Ports {
		if p.Protocol == "TCP" {
			its.Ports = append(its.Ports, p.Port)
		}
	}
	if s.Spec.ClusterIP != "None" {
		its.ip = s.Spec.ClusterIP
	}
	if its.ip != "" && its.webPort() != 0 {
		its.Address = its.Name + "." + its.Namespace + kubeNames
	}
	return its
}

func (n *kubeNode) tell() node {
	its := node{Name: n.Metadata.Name, Version: n.Status.NodeInfo.KubeletVersion}
	_, its.Server = n.Metadata.Labels["node-role.kubernetes.io/control-plane"]
	its.CPUs, _ = strconv.Atoi(n.Status.Capacity["cpu"])
	kilobytes, _ := strconv.Atoi(strings.TrimSuffix(n.Status.Capacity["memory"], "Ki"))
	its.MemoryMB = kilobytes >> 10
	for _, c := range n.Status.Conditions {
		if c.Type == "Ready" {
			its.Ready = c.Status == "True"
		}
	}
	for _, a := range n.Status.Addresses {
		if a.Type == "InternalIP" && its.Address == "" {
			its.Address = a.Address
		}
	}
	return its
}

func (w *kubeWorkload) tell(kind string) workload {
	its := workload{
		Kind: kind, Namespace: w.Metadata.Namespace, Name: w.Metadata.Name, Created: w.Metadata.CreationTimestamp.Unix(),
		Ready: max(w.Status.ReadyReplicas, w.Status.NumberReady), Wanted: max(w.Spec.Replicas, w.Status.DesiredNumberScheduled),
	}
	for _, c := range w.Spec.Template.Spec.Containers {
		its.Images = append(its.Images, c.Image)
	}
	return its
}

// shelf has the objects of one kind that Kubernetes told us about, by their UID.
type shelf[T any] map[string]T

// put does what an event says.
func (s shelf[T]) put(event string, object jsontext.Value, tell func(jsontext.Value) (T, string, error)) error {
	its, uid, err := tell(object)
	if err != nil {
		return err
	}
	if event == "DELETED" {
		delete(s, uid)
	} else {
		s[uid] = its
	}
	return nil
}

func (s shelf[T]) sorted(compare func(a, b T) int) []T {
	all := make([]T, 0, len(s))
	for _, its := range s {
		all = append(all, its)
	}
	slices.SortFunc(all, compare)
	return all
}

// kubeSeen changes only in the functions that follow sends.
type kubeSeen struct {
	follows   map[string]bool // the paths that Kubernetes answers for
	nodes     shelf[node]
	workloads map[string]shelf[workload]
	pods      shelf[pod]
	services  shelf[service]
}

var kubePaths = map[string]string{
	"nodes": "/api/v1/nodes", "pods": "/api/v1/pods", "services": "/api/v1/services",
	"deployment": "/apis/apps/v1/deployments", "statefulset": "/apis/apps/v1/statefulsets", "daemonset": "/apis/apps/v1/daemonsets",
}

func newKubeSeen() *kubeSeen {
	return &kubeSeen{follows: map[string]bool{}, workloads: map[string]shelf[workload]{}}
}

func (s *kubeSeen) forget(kind string) {
	delete(s.follows, kind)
	switch kind {
	case "nodes":
		s.nodes = shelf[node]{}
	case "pods":
		s.pods = shelf[pod]{}
	case "services":
		s.services = shelf[service]{}
	default:
		s.workloads[kind] = shelf[workload]{}
	}
}

func (s *kubeSeen) hear(kind, event string, object jsontext.Value) error {
	switch kind {
	case "nodes":
		return s.nodes.put(event, object, func(v jsontext.Value) (node, string, error) {
			var n kubeNode
			err := json.Unmarshal(v, &n)
			return n.tell(), n.Metadata.UID, err
		})
	case "pods":
		return s.pods.put(event, object, func(v jsontext.Value) (pod, string, error) {
			var p kubePod
			err := json.Unmarshal(v, &p)
			return p.tell(), p.Metadata.UID, err
		})
	case "services":
		return s.services.put(event, object, func(v jsontext.Value) (service, string, error) {
			var its kubeService
			err := json.Unmarshal(v, &its)
			return its.tell(), its.Metadata.UID, err
		})
	}
	return s.workloads[kind].put(event, object, func(v jsontext.Value) (workload, string, error) {
		var w kubeWorkload
		err := json.Unmarshal(v, &w)
		return w.tell(kind), w.Metadata.UID, err
	})
}

func (s *kubeSeen) now() inKubernetes {
	if len(s.follows) < len(kubePaths) {
		return inKubernetes{}
	}
	work := shelf[workload]{}
	for _, all := range s.workloads {
		for uid, its := range all {
			work[uid] = its
		}
	}
	return inKubernetes{
		On:    true,
		Nodes: s.nodes.sorted(func(a, b node) int { return cmp.Compare(a.Name, b.Name) }),
		Workloads: work.sorted(func(a, b workload) int {
			return cmp.Or(cmp.Compare(a.Namespace, b.Namespace), cmp.Compare(a.Name, b.Name), cmp.Compare(a.Kind, b.Kind))
		}),
		Pods: s.pods.sorted(func(a, b pod) int {
			return cmp.Or(cmp.Compare(a.Namespace, b.Namespace), cmp.Compare(a.Name, b.Name))
		}),
		Services: s.services.sorted(func(a, b service) int {
			return cmp.Or(cmp.Compare(a.Namespace, b.Namespace), cmp.Compare(a.Name, b.Name))
		}),
	}
}

// follow tells all that there is of a kind, and then what changes. When Kubernetes is gone it waits for it.
func (k *kubeAPI) follow(kind string, news chan<- func(*kubeSeen)) {
	version := "" // of the last news
	for ; ; time.Sleep(time.Second) {
		query := url.Values{"watch": {"1"}, "allowWatchBookmarks": {"1"}}
		if version != "" {
			query.Set("resourceVersion", version)
		}
		r, err := k.get(kubePaths[kind], query)
		switch {
		case err != nil && version != "":
			version = ""
			continue
		case err != nil:
			news <- func(s *kubeSeen) { s.forget(kind) }
			continue
		case version == "":
			news <- func(s *kubeSeen) { s.forget(kind); s.follows[kind] = true }
		}
		for events := jsontext.NewDecoder(r.Body); ; {
			var event struct {
				Type   string         `json:"type"`
				Object jsontext.Value `json:"object"`
			}
			if json.UnmarshalDecode(events, &event) != nil {
				break // Kubernetes ends each watch after a while.
			}
			if event.Type == "ERROR" { // That version is too old.
				version = ""
				break
			}
			var its struct {
				Metadata kubeMeta `json:"metadata"`
			}
			if json.Unmarshal(event.Object, &its) == nil {
				version = its.Metadata.ResourceVersion
			}
			if event.Type == "BOOKMARK" {
				continue
			}
			news <- func(s *kubeSeen) {
				if err := s.hear(kind, event.Type, event.Object); err != nil {
					logEnd(kind, err)
				}
			}
		}
		r.Body.Close()
	}
}

// watchKubernetes prints what Kubernetes has on one line, each time something is different.
func (m *Machine) watchKubernetes() error {
	endWithInput()
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	gone := make(chan error, 1)
	go func() { gone <- client.Wait() }()
	print := func(now inKubernetes) ([]byte, error) {
		line, err := json.Marshal(now)
		if err == nil {
			_, err = fmt.Printf("%s\n", line)
		}
		return line, err
	}
	api, err := newKubeAPI(client)
	if err != nil {
		if _, err := print(inKubernetes{}); err != nil {
			return err
		}
	}
	for ; err != nil; api, err = newKubeAPI(client) {
		select {
		case err := <-gone:
			return problemf("lost", "lost the connection to %s: %w", m.Name, err)
		case <-time.After(2 * time.Second):
		}
	}
	news := make(chan func(*kubeSeen), 1000)
	for kind := range kubePaths {
		go api.follow(kind, news)
	}
	seen := newKubeSeen()
	var last []byte
	for {
		select {
		case change := <-news:
			change(seen)
		case err := <-gone:
			return problemf("lost", "lost the connection to %s: %w", m.Name, err)
		}
		for quiet := time.After(200 * time.Millisecond); quiet != nil; {
			select {
			case change := <-news:
				change(seen)
			case <-quiet:
				quiet = nil
			}
		}
		line, err := json.Marshal(seen.now())
		if err != nil {
			return err
		}
		if bytes.Equal(line, last) {
			continue
		}
		if last, err = print(seen.now()); err != nil {
			return err
		}
	}
}

// podLogs prints the end of what the containers of a pod wrote, and goes on until our input ends.
func (m *Machine) podLogs(namespace, name string, containers []string) error {
	endWithInput()
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	api, err := newKubeAPI(client)
	if err != nil {
		return err
	}
	log := func(to io.Writer, container string, lines int) error {
		return api.log(to, namespace, name, container, lines)
	}
	if len(containers) == 1 {
		return log(os.Stdout, containers[0], longestLog)
	}
	return logsOfSeveral(os.Stdout, containers, log)
}

// log goes on when the container is started again. Until then Kubernetes still has the log of the one that ended.
func (k *kubeAPI) log(to io.Writer, namespace, name, container string, lines int) error {
	path := "/api/v1/namespaces/" + url.PathEscape(namespace) + "/pods/" + url.PathEscape(name)
	last, ended, failed := "", time.Time{}, 0
	for ; ; time.Sleep(time.Second) {
		r, err := k.get(path, nil)
		if err != nil {
			return err
		}
		var its kubePod
		err = json.UnmarshalRead(r.Body, &its)
		r.Body.Close()
		if err != nil {
			return err
		}
		if !slices.ContainsFunc(its.Spec.Containers, func(c kubeContainer) bool { return c.Name == container }) {
			return fmt.Errorf("%s has no container %s", name, container)
		}
		over := its.Status.Phase == "Succeeded" || its.Status.Phase == "Failed"
		var now kubeContainerStatus
		if i := slices.IndexFunc(its.Status.ContainerStatuses, func(s kubeContainerStatus) bool { return s.Name == container }); i >= 0 {
			now = its.Status.ContainerStatuses[i]
		}
		query := url.Values{"follow": {"true"}, "container": {container}}
		switch {
		case now.ContainerID == "" || now.ContainerID == last && now.State.Running == nil:
			if over {
				return nil
			}
			continue
		case last == "":
			query.Set("tailLines", strconv.Itoa(lines))
		case now.ContainerID == last:
			clock, err := http.ParseTime(r.Header.Get("Date"))
			if err != nil {
				return err
			}
			query.Set("sinceTime", clock.Add(-time.Since(ended)).UTC().Format(time.RFC3339))
		}
		r, err = k.get(path+"/log", query)
		if err != nil {
			if failed++; over || failed == 5 {
				return err
			}
			continue // The container may have ended in between.
		}
		failed = 0
		_, err = io.Copy(to, r.Body)
		r.Body.Close()
		if err != nil {
			return err
		}
		last, ended = now.ContainerID, time.Now()
	}
}
