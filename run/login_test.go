//go:build linux

package main

import (
	"errors"
	"io"
	"net"
	"path/filepath"
	"testing"
	"time"
)

// line plays what vm.exe sends, one after the other, and how each of them goes away.
type line struct {
	calls []string
	open  string
}

func (l *line) Write(b []byte) (int, error) {
	if len(l.calls) == 0 {
		return 0, errors.New("QEMU has ended")
	}
	l.open, l.calls = l.calls[0], l.calls[1:]
	return len(b), nil
}

func (l *line) Read(b []byte) (int, error) {
	if l.open == "" {
		return 0, io.EOF
	}
	n := copy(b, l.open)
	l.open = l.open[n:]
	return n, nil
}

// One vm.exe that goes away must not keep the next one out.
func TestEveryCallIsAnswered(t *testing.T) {
	ports := make(chan string, 3)
	if err := answer(&line{calls: []string{"1001\n", "", "1002\n1003\n"}}, func(port string) { ports <- port }); err == nil {
		t.Error("it goes on without a line")
	}
	seen := map[string]bool{<-ports: true, <-ports: true, <-ports: true}
	if !seen["1001"] || !seen["1002"] || !seen["1003"] {
		t.Errorf("got %v", seen)
	}
}

// Where SELinux is on, an SSH server behind a socket of systemd is at the other end.
func TestJoinPassesOnBothWaysUntilSSHDEnds(t *testing.T) {
	sockets := map[string]string{"tcp": "127.0.0.1:0", "unix": filepath.Join(t.TempDir(), "sshd")}
	near, far := map[string]net.Conn{}, map[string]net.Conn{}
	for network, address := range sockets {
		l, err := net.Listen(network, address)
		if err != nil {
			t.Fatal(err)
		}
		defer l.Close()
		if near[network], err = net.Dial(network, l.Addr().String()); err != nil {
			t.Fatal(err)
		}
		if far[network], err = l.Accept(); err != nil {
			t.Fatal(err)
		}
		far[network].SetDeadline(time.Now().Add(10 * time.Second))
	}
	ended := make(chan error)
	go func() {
		defer near["tcp"].Close()
		ended <- join(near["tcp"].(*net.TCPConn), near["unix"].(*net.UnixConn))
	}()

	io.WriteString(far["tcp"], "from Windows")
	far["tcp"].(*net.TCPConn).CloseWrite()
	if got, err := io.ReadAll(far["unix"]); string(got) != "from Windows" {
		t.Errorf("sshd got %q, %v", got, err)
	}
	io.WriteString(far["unix"], "from sshd")
	far["unix"].Close()
	if err := <-ended; err != nil {
		t.Error(err)
	}
	if got, err := io.ReadAll(far["tcp"]); string(got) != "from sshd" {
		t.Errorf("Windows got %q, %v", got, err)
	}
}
