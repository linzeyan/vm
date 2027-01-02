package main

import (
	"bufio"
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"slices"
	"strconv"
	"strings"
	"time"

	"golang.org/x/crypto/ssh"
)

// byName leads http://web.localhost on Windows to the container web, whether or not it has a port of the machine.
type byName struct {
	containers func() ([]container, error)
	services   func() ([]service, error)
	dial       func(network, address string) (net.Conn, error)
}

// namesFile is there while the names work: one machine at a time has port 80 of Windows.
const namesFile = "names"

func (m *Machine) hasNames() bool {
	_, err := os.Stat(m.path(namesFile))
	return err == nil
}

// byName needs a login of its own if Docker was switched on after ours: only the next login may talk to it.
func (m *Machine) byName(client *ssh.Client, isNew bool) (*byName, io.Closer, error) {
	login := client
	var end io.Closer = io.NopCloser(nil)
	if isNew {
		var err error
		if login, err = m.dial(context.Background()); err != nil {
			return nil, nil, err
		}
		end = login
	}
	services := func() ([]service, error) {
		if now, err := openMachine(m.Name); err == nil && now.KubernetesNodes > 1 {
			if _, err := output(client, routeToServices); err != nil {
				return nil, errors.New("its node does not run yet")
			}
		}
		api, err := newKubeAPI(client)
		if err != nil {
			return nil, err
		}
		defer api.CloseIdleConnections()
		return api.services()
	}
	return &byName{newDockerAPI(login.Dial).containers, services, client.Dial}, end, nil
}

const nameSuffix = ".localhost"

// address is what a container is called in a browser, "" if it seems to have no web page.
func (c *container) address() string {
	switch {
	case c.webPort == 0:
		return ""
	case c.Project != "" && c.Service != "":
		return strings.ToLower(c.Service + "." + c.Project + nameSuffix)
	}
	return strings.ToLower(c.Name + nameSuffix)
}

func (c *container) isCalled(host string) bool {
	return host == c.address() || host == strings.ToLower(c.Name)+nameSuffix
}

// webPort guesses which port has a web page. The one of a database is none.
func webPort(ports []int) int {
	for _, port := range []int{80, 8080, 3000, 8000, 5000} {
		if slices.Contains(ports, port) {
			return port
		}
	}
	other := []int{22, 25, 53, 443, 1433, 1521, 2181, 2379, 3306, 4222, 5432, 5672, 6379, 6443, 9092, 9153, 9300, 11211, 27017}
	ports = slices.DeleteFunc(slices.Clone(ports), func(port int) bool { return slices.Contains(other, port) })
	if len(ports) == 0 {
		return 0
	}
	return slices.Min(ports)
}

// serve passes a connection on to the container that the browser wants, and all others to the port target of the machine.
// A browser has a connection for each name, so the first request tells where all of them go.
func (n *byName) serve(c net.Conn, target int) {
	defer c.Close()
	const longestHead = 1 << 20
	var seen bytes.Buffer
	host := ""
	request, err := http.ReadRequest(bufio.NewReader(io.TeeReader(io.LimitReader(c, longestHead), &seen)))
	if err == nil {
		host, _, _ = strings.Cut(strings.ToLower(request.Host), ":")
	}
	from := io.MultiReader(&seen, c)
	if !strings.HasSuffix(host, nameSuffix) {
		if target == 0 {
			refuse(c, "Nothing in the machine listens on port 80. The container web is at http://web.localhost.")
		} else if to, err := dialLocal(n.dial, target); err == nil {
			join(c, from, to)
		}
		return
	}
	address, why := n.find(host)
	if why != "" {
		refuse(c, why)
		return
	}
	to, err := n.dial("tcp", address)
	if err != nil {
		refuse(c, fmt.Sprintf("%s does not answer at %s yet.", strings.TrimSuffix(host, nameSuffix), address))
		return
	}
	join(c, from, to)
}

// find returns where in the machine the web page is, or why there is none.
func (n *byName) find(host string) (address, why string) {
	name := strings.TrimSuffix(host, nameSuffix)
	at := func(ip string, port int) string { return net.JoinHostPort(ip, strconv.Itoa(port)) }
	if strings.HasSuffix(host, kubeNames) {
		all, err := n.services()
		if err != nil {
			return "", "Kubernetes does not answer: " + err.Error()
		}
		i := slices.IndexFunc(all, func(its service) bool { return its.Address == host })
		if i < 0 {
			return "", fmt.Sprintf("No service with a web page is called %s. It is NAME.NAMESPACE%s.", name, kubeNames)
		}
		return at(all[i].ip, all[i].webPort()), ""
	}
	all, err := n.containers()
	if err != nil {
		return "", "Docker does not answer: " + err.Error()
	}
	i := slices.IndexFunc(all, func(its container) bool { return its.State == "running" && its.isCalled(host) })
	switch {
	case i < 0:
		return "", fmt.Sprintf("No container that runs is called %s.", name)
	case all[i].webPort == 0 || all[i].ip == "":
		return "", fmt.Sprintf("%s does not say which port has a web page: its image needs an EXPOSE.", all[i].Name)
	}
	return at(all[i].ip, all[i].webPort), ""
}

func refuse(c net.Conn, why string) {
	fmt.Fprintf(c, "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\nContent-Length: %d\r\n\r\n%s\n", len(why)+1, why)
	c.(interface{ CloseWrite() error }).CloseWrite()
	c.SetReadDeadline(time.Now().Add(5 * time.Second))
	io.Copy(io.Discard, c)
}
