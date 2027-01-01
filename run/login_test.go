//go:build linux

package main

import (
	"errors"
	"io"
	"net"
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

// Where SELinux is on, a connection inside the machine is between vm.exe and the SSH server.
func TestJoinPassesOnBothWaysUntilSSHDEnds(t *testing.T) {
	pairs := [2][2]*net.TCPConn{}
	for i := range pairs {
		l, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
		if err != nil {
			t.Fatal(err)
		}
		defer l.Close()
		stranger, err := net.Dial("tcp4", l.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		defer stranger.Close()
		if pairs[i][0], pairs[i][1], err = pair(l); err != nil {
			t.Fatal(err)
		}
		pairs[i][1].SetDeadline(time.Now().Add(10 * time.Second))
	}
	near, windows, ours, sshd := pairs[0][0], pairs[0][1], pairs[1][0], pairs[1][1]
	ended := make(chan error)
	go func() {
		defer near.Close()
		defer ours.Close()
		ended <- join(near, ours)
	}()

	io.WriteString(windows, "from Windows")
	windows.CloseWrite()
	if got, err := io.ReadAll(sshd); string(got) != "from Windows" {
		t.Errorf("sshd got %q, %v", got, err)
	}
	io.WriteString(sshd, "from sshd")
	sshd.Close()
	if err := <-ended; err != nil {
		t.Error(err)
	}
	if got, err := io.ReadAll(windows); string(got) != "from sshd" {
		t.Errorf("Windows got %q, %v", got, err)
	}
}
