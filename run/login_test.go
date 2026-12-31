//go:build linux

package main

import (
	"errors"
	"io"
	"testing"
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
