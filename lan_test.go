package main

import (
	"encoding/binary"
	"errors"
	"io"
	"net"
	"os"
	"slices"
	"testing"
	"time"
)

func TestLANLeadsFramesToTheirMachine(t *testing.T) {
	l := newLAN()
	cables := map[string]net.Conn{}
	for _, name := range []string{"a", "b", "c"} {
		ours, theirs := net.Pipe()
		cables[name] = theirs
		l.join(name, time.Time{}, ours)
		defer theirs.Close()
	}
	const all = "\xff\xff\xff\xff\xff\xff"
	card := func(name string) string { return "\x52\x54\x00\x76\x6d" + name }
	send := func(from, to, text string) {
		t.Helper()
		frame := to + card(from) + text
		if _, err := cables[from].Write(append(binary.BigEndian.AppendUint32(nil, uint32(len(frame))), frame...)); err != nil {
			t.Fatal(err)
		}
	}
	got := func(at string) string {
		cables[at].SetReadDeadline(time.Now().Add(200 * time.Millisecond))
		length := make([]byte, 4)
		if _, err := io.ReadFull(cables[at], length); err != nil {
			return ""
		}
		frame := make([]byte, binary.BigEndian.Uint32(length))
		if _, err := io.ReadFull(cables[at], frame); err != nil {
			t.Fatal(err)
		}
		return string(frame[12:])
	}
	see := func(what string, want ...string) {
		t.Helper()
		if all := []string{got("a"), got("b"), got("c")}; !slices.Equal(all, want) {
			t.Errorf("%s: a, b and c get %q, not %q", what, all, want)
		}
	}
	send("a", all, "who is b?")
	see("a question to all", "", "who is b?", "who is b?")
	send("b", card("a"), "me")
	see("the answer", "me", "", "")
	send("a", card("b"), "hello")
	see("a frame for b", "", "hello", "")
	send("a", card("c"), "are you there?")
	see("a frame for a machine that has said nothing yet", "", "are you there?", "are you there?")

	cables["b"].Close()
	for l.port("b") != nil {
		time.Sleep(time.Millisecond)
	}
	ours, theirs := net.Pipe()
	cables["b"] = theirs
	defer theirs.Close()
	l.join("b", time.Time{}, ours)
	send("a", card("b"), "again")
	see("a frame for b after it was off, which can be in another place", "", "again", "again")

	cables["c"].Close()
	for range 2000 {
		send("a", card("b"), "nobody reads this")
	}
	if text := got("b"); text != "nobody reads this" {
		t.Errorf("b gets %q after a flood", text)
	}
}

// QEMU on Windows takes the card of a machine away without ending the connection.
func TestLANFollowsItsMachines(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "a", Node: 1}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	plugIn := func() (net.Listener, chan net.Conn) {
		t.Helper()
		socket, err := net.Listen("unix", m.path(lanSocket))
		if err != nil {
			t.Fatal(err)
		}
		cables := make(chan net.Conn, 9)
		go func() {
			for {
				c, err := socket.Accept()
				if err != nil {
					return
				}
				cables <- c
			}
		}()
		return socket, cables
	}
	wait := func(cables chan net.Conn) net.Conn {
		t.Helper()
		select {
		case c := <-cables:
			return c
		case <-time.After(5 * time.Second):
			t.Fatal("the switch does not connect")
			return nil
		}
	}

	l := newLAN()
	l.follow(m)
	if l.port("a") != nil {
		t.Error("a machine without a card is connected")
	}
	socket, cables := plugIn()
	l.follow(m)
	first := wait(cables)
	defer first.Close()
	l.follow(m)
	if len(cables) != 0 {
		t.Error("a machine that is connected gets a second connection")
	}

	socket.Close()
	l.follow(m)
	if l.port("a") != nil {
		t.Error("a machine whose card is gone is still connected")
	}
	first.SetReadDeadline(time.Now().Add(5 * time.Second))
	if _, err := first.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
		t.Errorf("its connection is not ended: %v", err)
	}

	socket, cables = plugIn()
	l.follow(m)
	second := wait(cables)
	defer second.Close()
	socket.Close()
	socket, cables = plugIn()
	defer socket.Close()
	l.follow(m)
	wait(cables).Close()
}

func TestLANCardTellsTheAddress(t *testing.T) {
	m := &Machine{Node: 12}
	if m.lanCard() != "52:54:00:76:6d:0c" || m.lanAddress() != "198.19.0.12" {
		t.Errorf("node 12 has the card %s and the address %s", m.lanCard(), m.lanAddress())
	}
}
