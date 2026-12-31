//go:build linux

// Command vm-run runs inside the machine. Linux starts it for every .exe, and it lets Windows run that program.
// Under the name wslpath it converts paths between Linux and Windows, and under the name vm-login it lets vm.exe in.
package main

import (
	"encoding/binary"
	"fmt"
	"io"
	"net"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"

	"golang.org/x/term"

	"vm/interop"
)

func main() {
	switch filepath.Base(os.Args[0]) {
	case "wslpath":
		os.Exit(wslpath(os.Args[1:]))
	case "vm-login":
		fail(logins())
	}
	if len(os.Args) < 2 {
		fmt.Fprintln(os.Stderr, "usage: vm-run PROGRAM.exe [ARG...]")
		os.Exit(2)
	}
	switch os.Args[1] {
	case interop.Watch:
		watch()
		return
	case interop.ShowFiles:
		if err := showFiles(os.Args[2], os.Args[3]); err != nil {
			fail(err)
		}
		return
	case interop.JoinLAN:
		if err := joinLAN(); err != nil {
			fail(err)
		}
		return
	case interop.Install:
		if err := install(); err != nil {
			fail(err)
		}
		return
	}
	code, err := run(os.Args[1], os.Args[2:])
	if err != nil {
		fail(err)
	}
	os.Exit(code)
}

func fail(err error) {
	fmt.Fprintln(os.Stderr, "vm:", err)
	os.Exit(126)
}

func run(program string, args []string) (int, error) {
	path, err := filepath.EvalSymlinks(program)
	if err != nil {
		return 0, err
	}
	if path, err = filepath.Abs(path); err != nil {
		return 0, err
	}
	dir, err := os.Getwd()
	if err != nil {
		return 0, err
	}
	c, err := net.Dial("unix", interop.Socket)
	if err != nil {
		return 0, fmt.Errorf("cannot reach Windows: %w", err)
	}
	conn := &interop.Conn{Conn: c}
	defer conn.Close()

	in, out := int(os.Stdin.Fd()), int(os.Stdout.Fd())
	start := interop.Start{TTY: term.IsTerminal(in) && term.IsTerminal(out)}
	letter := drive()
	var ok bool
	if start.Path, ok = interop.WindowsPath(path, letter); !ok {
		return 0, fmt.Errorf("%s is not on /mnt/c, and this machine has no drive in Windows now", path)
	}
	start.Dir, _ = interop.WindowsPath(dir, letter)
	for _, a := range args {
		if path, ok := interop.WindowsPath(a, ""); ok {
			a = path
		}
		start.Args = append(start.Args, a)
	}
	start.Env = windowsEnv(os.Getenv("WSLENV"), letter)
	if start.TTY {
		start.Size = size(out)
		old, err := term.MakeRaw(in)
		if err != nil {
			return 0, err
		}
		defer term.Restore(in, old)
	}
	if err := conn.SendValue(interop.Starting, start); err != nil {
		return 0, err
	}
	if start.TTY {
		resized := make(chan os.Signal, 1)
		signal.Notify(resized, syscall.SIGWINCH)
		go func() {
			for range resized {
				conn.SendValue(interop.Resize, size(out))
			}
		}()
	}
	go func() {
		if _, err := io.Copy(conn.Writer(interop.Stdin), os.Stdin); err == nil {
			conn.Send(interop.StdinEnd, nil)
		}
	}()

	for {
		kind, data, err := conn.Receive()
		if err != nil {
			return 0, fmt.Errorf("lost the connection to Windows: %w", err)
		}
		switch kind {
		case interop.Stdout:
			_, err = os.Stdout.Write(data)
		case interop.Stderr:
			_, err = os.Stderr.Write(data)
		case interop.Exit:
			return exitCode(binary.BigEndian.Uint32(data)), nil
		}
		if err != nil {
			return 0, err
		}
	}
}

// windowsEnv returns the variables that Windows programs get. WSLENV lists them as in WSL, like "NAME:FOLDER/p:FOLDERS/l".
func windowsEnv(list, drive string) []string {
	var env []string
	for entry := range strings.SplitSeq(list, ":") {
		name, flags, _ := strings.Cut(entry, "/")
		value := os.Getenv(name)
		if value == "" || strings.Trim(flags, "plw") != "" {
			continue
		}
		if strings.ContainsAny(flags, "pl") {
			paths := strings.Split(value, ":")
			for i, p := range paths {
				if path, ok := interop.WindowsPath(p, drive); ok {
					paths[i] = path
				}
			}
			value = strings.Join(paths, ";")
		}
		env = append(env, name+"="+value)
	}
	return env
}

// exitCode fits a Windows exit code into the 8 bits Linux has, without turning a failure into 0.
func exitCode(code uint32) int {
	if code != 0 && code&0xff == 0 {
		return 1
	}
	return int(code & 0xff)
}

func size(fd int) interop.Size {
	columns, rows, err := term.GetSize(fd)
	if err != nil || columns <= 0 || rows <= 0 {
		return interop.Size{Columns: 80, Rows: 25}
	}
	return interop.Size{Columns: int16(columns), Rows: int16(rows)}
}

func drive() string {
	b, _ := os.ReadFile(interop.DriveFile)
	return string(b)
}

func wslpath(args []string) int {
	mode := "-u"
	if len(args) == 2 {
		mode, args = args[0], args[1:]
	}
	if len(args) != 1 || mode != "-u" && mode != "-w" && mode != "-m" {
		fmt.Fprintln(os.Stderr, "usage: wslpath [-u | -w | -m] PATH")
		return 2
	}
	path, ok := args[0], false
	if mode == "-u" {
		path, ok = interop.LinuxPath(path, drive())
	} else if abs, err := filepath.Abs(path); err == nil {
		path, ok = interop.WindowsPath(abs, drive())
	}
	if !ok {
		fmt.Fprintf(os.Stderr, "wslpath: %s is not a path that both sides can see\n", args[0])
		return 1
	}
	if mode == "-m" {
		path = interop.ForwardSlashes(path)
	}
	fmt.Println(path)
	return 0
}
