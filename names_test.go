package main

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestWebPort(t *testing.T) {
	for _, c := range []struct {
		ports []int
		want  int
	}{
		{nil, 0}, {[]int{443, 80}, 80}, {[]int{9000, 3000}, 3000}, {[]int{5432}, 0}, {[]int{9001, 9000}, 9000}, {[]int{6379, 8001}, 8001},
	} {
		if got := webPort(c.ports); got != c.want {
			t.Errorf("webPort(%v) = %d, not %d", c.ports, got, c.want)
		}
	}
}

// answers is a web server that says what it is and what it was asked for.
func answers(t *testing.T, name string) (address string) {
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		fmt.Fprintf(w, "%s %s %s %s", name, r.Host, r.URL.Path, body)
	}))
	t.Cleanup(s.Close)
	return s.Listener.Addr().String()
}

func TestNamesLeadToContainers(t *testing.T) {
	leads := map[string]string{
		"172.17.0.2:80": answers(t, "web"), "172.18.0.2:3000": answers(t, "api"), "127.0.0.1:8080": answers(t, "machine"),
		"10.43.0.9:8080": answers(t, "service"),
	}
	all := []container{
		{Name: "Web", State: "running", ip: "172.17.0.2", webPort: 80},
		{Name: "shop-api-1", Project: "shop", Service: "api", State: "running", ip: "172.18.0.2", webPort: 3000},
		{Name: "db", State: "running", ip: "172.17.0.3"},
		{Name: "slow", State: "running", ip: "172.17.0.4", webPort: 80},
		{Name: "old", State: "exited"},
	}
	n := &byName{
		containers: func() ([]container, error) { return all, nil },
		services: func() ([]service, error) {
			return []service{{Name: "web", Namespace: "default", Ports: []int{443, 8080}, Address: "web.default.k8s.localhost", ip: "10.43.0.9"}}, nil
		},
		dial: func(network, address string) (net.Conn, error) {
			if to, ok := leads[address]; ok {
				return net.Dial(network, to)
			}
			return nil, errors.New("refused")
		},
	}
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	target := make(chan int, 1)
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			go n.serve(c, <-target)
		}
	}()
	for _, c := range []struct {
		host   string
		target int
		want   string
	}{
		{"web.localhost", 0, "200 web web.localhost /a?b body"},
		{"WEB.localhost:80", 8080, "200 web WEB.localhost:80 /a?b body"},
		{"api.shop.localhost", 0, "200 api api.shop.localhost /a?b body"},
		{"shop-api-1.localhost", 0, "200 api shop-api-1.localhost /a?b body"},
		{"localhost", 8080, "200 machine localhost /a?b body"},
		{"localhost", 0, "502 Nothing in the machine listens on port 80"},
		{"db.localhost", 8080, "502 db does not say which port has a web page"},
		{"slow.localhost", 8080, "502 slow does not answer at 172.17.0.4:80 yet"},
		{"web.default.k8s.localhost", 0, "200 service web.default.k8s.localhost /a?b body"},
		{"db.default.k8s.localhost", 0, "502 No service with a web page is called db.default.k8s"},
		{"old.localhost", 8080, "502 No container that runs is called old"},
	} {
		target <- c.target
		to, err := net.Dial("tcp", l.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		fmt.Fprintf(to, "POST /a%%3Fb HTTP/1.1\r\nHost: %s\r\nContent-Length: 4\r\n\r\nbo", c.host)
		time.Sleep(20 * time.Millisecond) // Who refuses has answered by now.
		fmt.Fprint(to, "dy")
		r, err := http.ReadResponse(bufio.NewReader(to), nil)
		if err != nil {
			t.Fatalf("%s: %v", c.host, err)
		}
		body, _ := io.ReadAll(r.Body)
		to.Close()
		if got := fmt.Sprintf("%d %s", r.StatusCode, body); !strings.HasPrefix(got, c.want) {
			t.Errorf("%s answers %q, not %q", c.host, got, c.want)
		}
	}
}
