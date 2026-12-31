package main

import (
	"encoding/binary"
	"io"
	"net"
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
		l.join(name, ours)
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
	for l.has("b") {
		time.Sleep(time.Millisecond)
	}
	ours, theirs := net.Pipe()
	cables["b"] = theirs
	defer theirs.Close()
	l.join("b", ours)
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

func TestLANCardTellsTheAddress(t *testing.T) {
	m := &Machine{Node: 12}
	if m.lanCard() != "52:54:00:76:6d:0c" || m.lanAddress() != "198.19.0.12" {
		t.Errorf("node 12 has the card %s and the address %s", m.lanCard(), m.lanAddress())
	}
}
