package main

import (
	"cmp"
	"errors"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	"golang.org/x/crypto/ssh"

	"vm/interop"
)

const (
	defaultNodes = 3
	mostNodes    = 254
)

func clusterCommand(name, what string, args []string) error {
	if err := checkName(name); err != nil {
		return err
	}
	if what == "new" {
		return newCluster(name, args)
	}
	members, err := clusterMembers(name)
	if err != nil {
		return err
	}
	args, yes := takeFlag(args, "--yes", what == "rm")
	if len(args) > 0 {
		return errUsage
	}
	if len(members) == 0 {
		return fmt.Errorf("there is no cluster called %s", name)
	}
	switch what {
	case "start":
		return startCluster(name, members)
	case "stop":
		return forAll(members, func(_ int, m *Machine) error { return m.stop(false) })
	case "rm":
		if !yes && !confirm(fmt.Sprintf("Delete the cluster %s, and the machines that were made for it?", name)) {
			return errors.New("nothing deleted")
		}
		return forAll(members, func(_ int, m *Machine) error { return m.leaveCluster() })
	}
	return errUsage
}

func clusterMembers(name string) ([]*Machine, error) {
	all, err := machines()
	all = slices.DeleteFunc(all, func(m *Machine) bool { return m.Cluster != name })
	slices.SortFunc(all, func(a, b *Machine) int { return cmp.Compare(a.Node, b.Node) })
	return all, err
}

// forAll does something with several machines at the same time.
func forAll(all []*Machine, do func(i int, m *Machine) error) error {
	problems := make([]error, len(all))
	var each sync.WaitGroup
	for i, m := range all {
		each.Go(func() {
			if err := do(i, m); err != nil {
				problems[i] = fmt.Errorf("%s: %w", m.Name, err)
			}
		})
	}
	each.Wait()
	return errors.Join(problems...)
}

// newCluster goes on with one that is not complete.
func newCluster(name string, args []string) error {
	unlock, err := waitForLock(filepath.Join(dataDir(), "clusters.lock"), "a cluster")
	if err != nil {
		return err
	}
	defer unlock()
	members, err := clusterMembers(name)
	if err != nil {
		return err
	}
	size := &Machine{System: defaultSystem, User: defaultUser, CPUs: 1, MemoryMB: 3072, DiskGB: 20}
	nodes := 0
	flags, err := size.sizeFlags(args, smallestDiskGB, func(flags *flag.FlagSet) {
		flags.IntVar(&nodes, "nodes", 0, "")
		flags.StringVar(&size.System, "os", size.System, "")
	})
	if err != nil {
		return err
	}
	for _, chosen := range flags.Args() {
		m, err := openMachine(chosen)
		if err != nil {
			return err
		}
		if err := m.canJoin(name); err != nil {
			return err
		}
		if m.Cluster == "" {
			members = append(members, m)
		}
	}
	nodes = cmp.Or(nodes, max(defaultNodes, len(members)))
	if nodes < len(members) || nodes > mostNodes {
		return fmt.Errorf("a cluster of %d machines cannot have %d nodes", len(members), nodes)
	}
	for i := 1; len(members) < nodes; i++ {
		m := *size
		m.Name, m.Made = fmt.Sprintf("%s-%d", name, i), true
		if err := checkName(m.Name); err != nil {
			return err
		}
		if _, err := openMachine(m.Name); err == nil {
			continue
		}
		tell("creating", "creating %s", m.Name)
		if err := m.create(); err != nil {
			return err
		}
		// Each is a member at once: what has been made is not lost when the next one fails.
		if err := m.joinCluster(name); err != nil {
			return err
		}
		members = append(members, &m)
	}
	for _, m := range members {
		if err := m.joinCluster(name); err != nil {
			return err
		}
	}
	if err := startCluster(name, members); err != nil {
		return err
	}
	tell("done", "the cluster %s is ready: vm shell %s kubectl get nodes", name, serverOf(members).Name)
	return nil
}

func (m *Machine) canJoin(cluster string) error {
	switch {
	case m.Cluster != "" && m.Cluster != cluster:
		return fmt.Errorf("%s belongs to the cluster %s already", m.Name, m.Cluster)
	case m.Cluster == "" && m.Kubernetes:
		return fmt.Errorf("%s has a Kubernetes of its own, stop it first: vm kubernetes %s off", m.Name, m.Name)
	case m.Cluster == "" && m.KubernetesNodes > 0:
		return fmt.Errorf("%s has a Kubernetes of its own, delete it first: vm kubernetes %s rm", m.Name, m.Name)
	}
	return nil
}

func (m *Machine) joinCluster(name string) error {
	if m.Cluster == name {
		return nil
	}
	unlock, err := lockFile(lanLock()+".number", 10*time.Second)
	if err != nil {
		return err
	}
	defer unlock()
	all, err := machines()
	if err != nil {
		return err
	}
	number := freeNode(all)
	if number == 0 {
		return fmt.Errorf("all clusters together can have %d machines", mostNodes)
	}
	return m.change(func() { m.Cluster, m.Node = name, number })
}

func freeNode(all []*Machine) int {
	for n := 1; n <= mostNodes; n++ {
		if !slices.ContainsFunc(all, func(m *Machine) bool { return m.Node == n }) {
			return n
		}
	}
	return 0
}

// serverOf returns the machine with the server of Kubernetes, or the one that is best for it.
func serverOf(members []*Machine) *Machine {
	return slices.MaxFunc(members, func(a, b *Machine) int {
		has := func(m *Machine) int {
			if m.Kubernetes {
				return 1
			}
			return 0
		}
		return cmp.Or(cmp.Compare(has(a), has(b)), cmp.Compare(a.CPUs, b.CPUs), cmp.Compare(a.MemoryMB, b.MemoryMB), cmp.Compare(b.Node, a.Node))
	})
}

func startCluster(name string, members []*Machine) error {
	clients, cards := make([]*ssh.Client, len(members)), make([]string, len(members))
	defer func() {
		for _, client := range clients {
			if client != nil {
				client.Close()
			}
		}
	}()
	err := forAll(members, func(i int, m *Machine) (err error) {
		if clients[i], err = m.start(); err == nil {
			cards[i], err = m.connectToLAN(clients[i])
		}
		return err
	})
	if err != nil {
		return err
	}
	server := serverOf(members)
	at := slices.Index(members, server)
	if !server.Joined {
		tell("kubernetes", "setting up the server of %s in %s", name, server.Name)
		config := fmt.Sprintf(kubeOfCluster, server.lanAddress(), cards[at], server.lanAddress())
		if err := server.runKubeScript(clients[at], ofK3s(roleServer, config), "on"); err != nil {
			return err
		}
		if err := server.change(func() { server.Joined, server.Kubernetes = true, true }); err != nil {
			return err
		}
	}
	if !slices.ContainsFunc(members, func(m *Machine) bool { return !m.Joined }) {
		return nil
	}
	token, err := output(clients[at], "sudo cat /var/lib/rancher/k3s/server/node-token")
	if err != nil {
		return err
	}
	api, err := newKubeAPI(clients[at])
	if err != nil {
		return err
	}
	defer api.CloseIdleConnections()
	return forAll(members, func(i int, m *Machine) error {
		if m.Joined {
			return nil
		}
		tell("kubernetes", "setting up %s", m.Name)
		if err := copyK3s(clients[at], clients[i]); err != nil {
			return err
		}
		if err := api.forgetNode(m.Name, server.kubePatience()); err != nil {
			return err
		}
		config := fmt.Sprintf(kubeOfAgent, server.lanAddress(), token, m.lanAddress(), cards[i])
		if err := m.runKubeScript(clients[i], ofK3s(roleAgent, config), "on"); err != nil {
			return err
		}
		if err := api.waitForNode(m.Name, m.kubePatience()); err != nil {
			last, _ := output(clients[i], "sudo sh -c 'tail -n 50 /var/log/k3s-agent.log || journalctl -u k3s-agent -n 50 --no-pager'")
			log := m.path("kubernetes.log")
			return problemf("kubernetes", "%s does not join the cluster: %w\nOutput: %s", m.Name, errors.Join(err, os.WriteFile(log, []byte(last+"\n"), 0o600)), log)
		}
		return m.change(func() { m.Joined = true })
	})
}

const (
	kubeOfCluster = `node-ip: %s
flannel-iface: %s
advertise-address: %s
` + ofServer
	kubeOfAgent = `server: https://%s:6443
token: %s
node-ip: %s
flannel-iface: %s`
)

func output(client *ssh.Client, command string) (string, error) {
	s, err := client.NewSession()
	if err != nil {
		return "", err
	}
	defer s.Close()
	b, err := s.Output(command)
	return strings.TrimSpace(string(b)), err
}

// connectToLAN returns the name that the card for the other machines has in Linux.
func (m *Machine) connectToLAN(client *ssh.Client) (string, error) {
	for tries := range 20 {
		card, err := output(client, "sudo "+installedVMRun()+" "+interop.JoinLAN)
		if err != nil || card != "" {
			return card, err
		}
		if tries == 0 {
			if err := m.plugIn(); err != nil {
				return "", err
			}
		}
		time.Sleep(500 * time.Millisecond)
	}
	return "", errors.New("the network card for the cluster does not appear, restart the machine and try again")
}

// copyK3s saves a download, and all nodes have the same version.
func copyK3s(from, to *ssh.Client) error {
	const k3s = "/usr/local/bin/k3s"
	if _, err := output(to, "[ -x "+k3s+" ] || [ -s "+k3s+".new ]"); err == nil {
		return nil
	}
	read, err := from.NewSession()
	if err != nil {
		return err
	}
	defer read.Close()
	write, err := to.NewSession()
	if err != nil {
		return err
	}
	defer write.Close()
	if write.Stdin, err = read.StdoutPipe(); err != nil {
		return err
	}
	if err := read.Start("cat " + k3s); err != nil {
		return err
	}
	if err := write.Run("sudo sh -c 'mkdir -p /usr/local/bin && cat >" + k3s + ".part'"); err != nil {
		return err
	}
	if err := read.Wait(); err != nil {
		return err
	}
	_, err = output(to, "sudo mv "+k3s+".part "+k3s+".new")
	return err
}

// removeNode deletes a machine, and its node if the cluster is on.
func (m *Machine) removeNode() error {
	if err := m.remove(); err != nil {
		return err
	}
	members, err := clusterMembers(m.Cluster)
	if err != nil || len(members) == 0 {
		return err
	}
	server := serverOf(members)
	if !server.Kubernetes || !server.running() {
		return nil
	}
	client, err := server.waitForLogin()
	if err != nil {
		return err
	}
	defer client.Close()
	api, err := newKubeAPI(client)
	if err != nil {
		return err
	}
	return api.forgetNode(m.Name, 2*time.Minute)
}

// leaveCluster deletes the machine if it was made for the cluster.
func (m *Machine) leaveCluster() error {
	if m.Made {
		return m.remove()
	}
	client, err := m.start()
	if err != nil {
		return err
	}
	defer client.Close()
	if err := m.runKubeScript(client, ofK3s(roleAgent, ""), "remove"); err != nil {
		return err
	}
	if err := m.unplug(); err != nil {
		tell("warning", "%s is still in the network of the clusters until it is restarted: %v", m.Name, err)
	}
	return m.change(func() {
		m.Kubernetes, m.KubernetesInstalled, m.Cluster, m.Node, m.Joined = false, false, "", 0, false
	})
}
