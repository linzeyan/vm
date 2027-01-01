package main

import (
	"cmp"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"maps"
	"net"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"text/tabwriter"
	"time"

	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"
)

// Answers every line with the addresses that programs in the machine listen on, as Linux writes them: 0100007F:1F90.
const reportPorts = `while read -r _; do awk '$4 == "0A" { printf "%s ", $2 }' /proc/net/tcp /proc/net/tcp6; echo; done`

// forwarding is a port at localhost on Windows that leads to a port of the machine.
type forwarding struct {
	Windows int    `json:"windows"`
	Machine int    `json:"machine"`
	Problem string `json:"problem"`
	Added   bool   `json:"added"` // by the user, only for programs that ask

	listeners []net.Listener
	byName    *byName // if it is not nil, it leads the connections
}

const portsFile = "ports.json"

// listeningPorts leaves out programs that cannot be reached at localhost, the SSH server of the system, which only the
// user can open to Windows, and LLMNR.
func listeningPorts(report string) map[int]int {
	ports := map[int]int{}
	for entry := range strings.FieldsSeq(report) {
		address, port, _ := strings.Cut(entry, ":")
		switch address {
		case "00000000", "0100007F",
			"00000000000000000000000000000000", "00000000000000000000000001000000", "0000000000000000FFFF00000100007F":
			if p, err := strconv.ParseUint(port, 16, 16); err == nil && p != 22 && p != 5355 {
				ports[int(p)] = int(p)
			}
		}
	}
	return ports
}

// portsOfKubernetes are for its own parts. 6443 is not one of them: programs on Windows can use it.
var portsOfKubernetes = []int{6444, 10010, 10248, 10249, 10250, 10256, 10257, 10258, 10259}

// wantedPorts returns where each port of Windows leads in the machine.
func (m *Machine) wantedPorts(report string) map[int]int {
	want := listeningPorts(report)
	if m.Kubernetes || m.Cluster != "" {
		maps.DeleteFunc(want, func(port, _ int) bool { return slices.Contains(portsOfKubernetes, port) })
	}
	maps.Copy(want, m.Ports)
	return want
}

// forwardPorts makes every port of the machine available at localhost on Windows, until the connection ends.
func (m *Machine) forwardPorts(client *ssh.Client) error {
	os.Remove(m.path(portsFile))
	os.Remove(m.path(namesFile))
	report, err := ask(client, reportPorts)
	if err != nil {
		return err
	}
	const http = 80
	open := map[int]*forwarding{}
	defer func() {
		for _, f := range open {
			f.close()
		}
	}()
	settings := m
	var names *byName
	var ofDocker bool // The names were made when Docker was on.
	var tried time.Time
	for changed := true; ; waitASecond() {
		asked := time.Now()
		answer, err := report("")
		if err != nil {
			return err
		}
		logPause("the machine", time.Since(asked))
		if now, err := openMachine(m.Name); err == nil {
			settings = now
		}
		want, wantNames := settings.wantedPorts(answer), settings.Docker || settings.Kubernetes
		if wantNames && (names == nil || settings.Docker && !ofDocker) && time.Since(tried) > 10*time.Second {
			tried = time.Now()
			its, end, err := m.byName(client, !m.Docker)
			if err != nil {
				logEnd("the login for the names", err)
			} else {
				defer end.Close()
				names, ofDocker = its, settings.Docker
			}
		}
		wantNames = wantNames && names != nil
		if _, ok := want[http]; wantNames && !ok {
			want[http] = 0
		}
		namesOf := func(port int) *byName {
			if wantNames && port == http {
				return names
			}
			return nil
		}

		for port, f := range open {
			if target, ok := want[port]; !ok || target != f.Machine || f.byName != namesOf(port) {
				f.close()
				delete(open, port)
				changed = true
			}
		}
		for port, target := range want {
			old := open[port]
			if old != nil && old.Problem == "" {
				continue
			}
			open[port] = forward(client, port, target, namesOf(port))
			changed = changed || old == nil || old.Problem != open[port].Problem
		}
		if !changed {
			continue
		}
		if f := open[http]; f != nil && f.byName != nil && f.Problem == "" {
			err = os.WriteFile(m.path(namesFile), nil, 0o600)
		} else if err = os.Remove(m.path(namesFile)); errors.Is(err, os.ErrNotExist) {
			err = nil
		}
		if err != nil {
			return err
		}
		all := slices.SortedFunc(maps.Values(open), func(a, b *forwarding) int { return cmp.Compare(a.Windows, b.Windows) })
		all = slices.DeleteFunc(all, func(f *forwarding) bool { return f.Machine == 0 }) // only for names
		b, err := json.Marshal(all)
		if err != nil {
			return err
		}
		if err := os.WriteFile(m.path(portsFile), b, 0o600); err != nil {
			return err
		}
		changed = false
	}
}

func waitASecond() {
	begin := time.Now()
	time.Sleep(time.Second)
	logPause("Windows", time.Since(begin)-time.Second)
}

// logPause leaves a trace when nothing happened for a while, to tell afterwards who stood still.
func logPause(who string, d time.Duration) {
	if d > 3*time.Second {
		fmt.Fprintf(os.Stderr, "%s %s stood still for %.0f s\n", time.Now().Format(time.DateTime), who, d.Seconds())
	}
}

func forward(client *ssh.Client, port, target int, names *byName) *forwarding {
	f := &forwarding{Windows: port, Machine: target, byName: names}
	err := portUnused(port)
	for _, host := range []string{"127.0.0.1", "::1"} {
		if err != nil {
			break
		}
		var l net.Listener
		l, err = net.Listen("tcp", net.JoinHostPort(host, strconv.Itoa(port)))
		if err != nil {
			if host == "::1" && noIPv6(err) {
				err = nil
			}
			break
		}
		f.listeners = append(f.listeners, l)
		go func() {
			for {
				c, err := l.Accept()
				if err != nil {
					return
				}
				if names != nil {
					go names.serve(c, target)
				} else {
					go tunnel(client, c, target)
				}
			}
		}()
	}
	if err != nil {
		f.close()
		f.Problem = err.Error()
		if errors.Is(err, windows.WSAEADDRINUSE) || errors.Is(err, windows.WSAEACCES) {
			f.Problem = "in use or reserved on Windows"
		}
	}
	return f
}

func (f *forwarding) close() {
	for _, l := range f.listeners {
		l.Close()
	}
	f.listeners = nil
}

// portUnused fails when a program on Windows has the port at any address: ours would take its place at localhost.
func portUnused(port int) error {
	for family, anyAddress := range map[int]windows.Sockaddr{
		windows.AF_INET:  &windows.SockaddrInet4{Port: port},
		windows.AF_INET6: &windows.SockaddrInet6{Port: port},
	} {
		if err := bindAlone(family, anyAddress); err != nil && !noIPv6(err) {
			return err
		}
	}
	return nil
}

func bindAlone(family int, address windows.Sockaddr) error {
	const (
		exclusive = ^windows.SO_REUSEADDR // SO_EXCLUSIVEADDRUSE
		ipv6Only  = 27
	)
	s, err := windows.WSASocket(int32(family), windows.SOCK_STREAM, windows.IPPROTO_TCP, nil, 0, windows.WSA_FLAG_NO_HANDLE_INHERIT)
	if err != nil {
		return err
	}
	defer windows.Closesocket(s)
	if err := windows.SetsockoptInt(s, windows.SOL_SOCKET, exclusive, 1); err != nil {
		return err
	}
	if family == windows.AF_INET6 {
		if err := windows.SetsockoptInt(s, windows.IPPROTO_IPV6, ipv6Only, 0); err != nil {
			return err
		}
	}
	return windows.Bind(s, address)
}

func noIPv6(err error) bool {
	return errors.Is(err, windows.WSAEAFNOSUPPORT) || errors.Is(err, windows.WSAEADDRNOTAVAIL)
}

func tunnel(client *ssh.Client, c net.Conn, port int) {
	defer c.Close()
	if to, err := dialLocal(client.Dial, port); err == nil {
		join(c, c, to)
	}
}

func dialLocal(dial func(network, address string) (net.Conn, error), port int) (net.Conn, error) {
	to, err := dial("tcp", net.JoinHostPort("127.0.0.1", strconv.Itoa(port)))
	if err != nil {
		to, err = dial("tcp", net.JoinHostPort("::1", strconv.Itoa(port)))
	}
	return to, err
}

// join passes on both ways until both have ended. What comes from c is read from from.
func join(c net.Conn, from io.Reader, to net.Conn) {
	defer to.Close()
	var both sync.WaitGroup
	pass := func(to net.Conn, from io.Reader) {
		io.Copy(to, from)
		to.(interface{ CloseWrite() error }).CloseWrite()
	}
	both.Go(func() { pass(to, from) })
	both.Go(func() { pass(c, to) })
	both.Wait()
}

// port adds or removes a forwarding if args say so, and shows all of them.
func (m *Machine) port(args []string) error {
	args, remove := takeFlag(args, "--remove", true)
	if len(args) > 1 || remove && len(args) == 0 {
		return errUsage
	}
	changed, target := 0, 0
	if len(args) == 1 {
		var err error
		if changed, target, err = m.changePort(args[0], remove); err != nil {
			return err
		}
	}
	if !m.running() {
		tell("off", "%s is off", m.Name)
		return m.showPorts(m.addedPorts())
	}
	for range 50 {
		if all, err := m.readPorts(); err == nil {
			there := slices.ContainsFunc(all, func(f forwarding) bool { return f.Windows == changed && f.Machine == target })
			if changed == 0 || there != remove {
				return m.showPorts(all)
			}
		}
		time.Sleep(100 * time.Millisecond)
	}
	return fmt.Errorf("the background process of %s does not answer, see %s", m.Name, m.path("helper.log"))
}

// addedPorts are those that work when the machine is on, whatever runs in it.
func (m *Machine) addedPorts() []forwarding {
	all := make([]forwarding, 0, len(m.Ports))
	for _, p := range slices.Sorted(maps.Keys(m.Ports)) {
		all = append(all, forwarding{Windows: p, Machine: m.Ports[p]})
	}
	return all
}

// readPorts returns what the background process forwards at the moment.
func (m *Machine) readPorts() ([]forwarding, error) {
	b, err := os.ReadFile(m.path(portsFile))
	if err != nil {
		return nil, err
	}
	all := []forwarding{}
	return all, json.Unmarshal(b, &all)
}

func (m *Machine) markAdded(all []forwarding) {
	for i := range all {
		_, all[i].Added = m.Ports[all[i].Windows]
	}
}

// changePort saves one forwarding, written as WINDOWS:MACHINE, or as WINDOWS to remove it.
func (m *Machine) changePort(arg string, remove bool) (port, target int, err error) {
	from, to, both := strings.Cut(arg, ":")
	number, err1 := strconv.ParseUint(from, 10, 16)
	targetNumber, err2 := strconv.ParseUint(cmp.Or(to, "0"), 10, 16)
	port, target = int(number), int(targetNumber)
	if err1 != nil || err2 != nil || port == 0 || both == remove || both && target == 0 {
		return 0, 0, errUsage
	}
	unlock, err := m.lock()
	if err != nil {
		return 0, 0, err
	}
	defer unlock()
	if remove {
		var ok bool
		if target, ok = m.Ports[port]; !ok {
			return 0, 0, fmt.Errorf("localhost:%d was not added with vm port", port)
		}
		delete(m.Ports, port)
	} else {
		if m.Ports == nil {
			m.Ports = map[int]int{}
		}
		m.Ports[port] = target
	}
	return port, target, m.save()
}

func (m *Machine) showPorts(all []forwarding) error {
	if asJSON {
		m.markAdded(all)
		return printJSON(all)
	}
	if len(all) == 0 {
		fmt.Fprintln(os.Stderr, "no port is forwarded")
		return nil
	}
	w := tabwriter.NewWriter(os.Stdout, 0, 0, 3, ' ', 0)
	fmt.Fprintln(w, "WINDOWS\tMACHINE")
	for _, f := range all {
		fmt.Fprintf(w, "localhost:%d\t%d", f.Windows, f.Machine)
		if f.Problem != "" {
			fmt.Fprintf(w, "\t%s, choose another: vm port %s %d:%d", f.Problem, m.Name, (f.Windows+10000)%65536, f.Machine)
		}
		fmt.Fprintln(w)
	}
	return w.Flush()
}
