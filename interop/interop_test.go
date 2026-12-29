package interop

import (
	"bytes"
	"io"
	"net"
	"testing"
)

func TestPaths(t *testing.T) {
	for linux, windows := range map[string]string{
		"/mnt/c":                `C:\`,
		"/mnt/c/Users/me/a b":   `C:\Users\me\a b`,
		"/mnt/c/Users/中文/x.txt": `C:\Users\中文\x.txt`,
		"/":                     `V:\`,
		"/home/dev/a.txt":       `V:\home\dev\a.txt`,
		"/mnt/cd":               `V:\mnt\cd`,
	} {
		if got, ok := WindowsPath(linux, "V:"); !ok || got != windows {
			t.Errorf("%s: got %s, want %s", linux, got, windows)
		}
		if got, ok := LinuxPath(windows, "V:"); !ok || got != linux {
			t.Errorf("%s: got %s, want %s", windows, got, linux)
		}
	}
	for windows, want := range map[string]string{`c:/Users/me/..`: "/mnt/c/Users", `v:/home\dev`: "/home/dev"} {
		if got, _ := LinuxPath(windows, "V:"); got != want {
			t.Errorf("%s: got %s, want %s", windows, got, want)
		}
	}
	for _, p := range []string{"/home/dev", "/mnt/cd", "/mnt/c/../d", "relative", "/c", ""} {
		if got, ok := WindowsPath(p, ""); ok {
			t.Errorf("%q is out of reach without a drive but became %s", p, got)
		}
	}
	for _, p := range []string{`D:\x`, `\\server\share`, `C:x`, "C:", "x", "", ":/x"} {
		if got, ok := LinuxPath(p, ""); ok {
			t.Errorf("%q is out of reach but became %s", p, got)
		}
	}
}

func TestMessagesArriveAsSent(t *testing.T) {
	a, b := net.Pipe()
	from, to := &Conn{Conn: a}, &Conn{Conn: b}
	long := bytes.Repeat([]byte("0123456789"), maxMessage/4)
	go func() {
		from.Send(StdinEnd, nil)
		from.Writer(Stdout).Write(long)
		from.Close()
	}()
	if kind, data, err := to.Receive(); kind != StdinEnd || len(data) != 0 || err != nil {
		t.Fatal(kind, data, err)
	}
	var got []byte
	for {
		kind, data, err := to.Receive()
		if err == io.EOF {
			break
		}
		if kind != Stdout || err != nil {
			t.Fatal(kind, err)
		}
		got = append(got, data...)
	}
	if !bytes.Equal(got, long) {
		t.Fatalf("got %d bytes, want %d", len(got), len(long))
	}
}

func TestTooLongMessageIsRefused(t *testing.T) {
	a, b := net.Pipe()
	go a.Write([]byte{byte(Stdin), 0xff, 0xff, 0xff, 0xff})
	if _, _, err := (&Conn{Conn: b}).Receive(); err == nil {
		t.Fatal("accepted a message of 4 GB")
	}
}
