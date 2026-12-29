package main

import (
	"cmp"
	"errors"
	"io"
	"os"
	"slices"
	"strings"
	"time"
	"unicode/utf16"

	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"
	"golang.org/x/term"
)

// shell runs command, or a login shell without one, and returns its exit code. Without from it gets no input.
func (m *Machine) shell(client *ssh.Client, command string, from *os.File, output io.Writer) (int, error) {
	s, err := client.NewSession()
	if err != nil {
		return 1, err
	}
	defer s.Close()
	s.Stdout, s.Stderr = output, os.Stderr
	stdin, err := s.StdinPipe()
	if err != nil {
		return 1, err
	}

	input := io.Reader(strings.NewReader(""))
	if from != nil {
		input = from
	}
	if from != nil && term.IsTerminal(int(from.Fd())) && term.IsTerminal(int(os.Stdout.Fd())) {
		restore, err := attachConsole(s)
		if err != nil {
			return 1, err
		}
		defer restore()
		input = &consoleReader{console: windows.Handle(from.Fd())}
	}
	if command == "" {
		err = s.Shell()
	} else {
		err = s.Start(command)
	}
	if err != nil {
		return 1, err
	}
	go func() {
		io.Copy(stdin, input)
		stdin.Close()
	}()

	err = s.Wait()
	if exit, ok := errors.AsType[*ssh.ExitError](err); ok {
		return exit.ExitStatus(), nil
	}
	if err != nil {
		return 255, problemf("lost", "lost the connection to %s: %w", m.Name, err)
	}
	return 0, nil
}

// commandLine keeps a single argument as it is, so that it can hold pipes; several arguments stay separate words.
func commandLine(args []string) string {
	if len(args) == 1 {
		return args[0]
	}
	quoted := make([]string, len(args))
	for i, a := range args {
		quoted[i] = quote(a)
	}
	return strings.Join(quoted, " ")
}

func quote(s string) string {
	return "'" + strings.ReplaceAll(s, "'", `'\''`) + "'"
}

// attachConsole gives the session a terminal of the size of this console, and passes keys and colors through as they are.
func attachConsole(s *ssh.Session) (restore func(), err error) {
	in, out := int(os.Stdin.Fd()), windows.Handle(os.Stdout.Fd())
	width, height, err := term.GetSize(int(out))
	if err != nil {
		return nil, err
	}
	if err := s.RequestPty(cmp.Or(os.Getenv("TERM"), "xterm-256color"), height, width, ssh.TerminalModes{}); err != nil {
		return nil, err
	}
	var outMode uint32
	if err := windows.GetConsoleMode(out, &outMode); err != nil {
		return nil, err
	}
	raw, err := term.MakeRaw(in)
	if err != nil {
		return nil, err
	}
	windows.SetConsoleMode(out, outMode|windows.ENABLE_PROCESSED_OUTPUT|windows.ENABLE_VIRTUAL_TERMINAL_PROCESSING|windows.DISABLE_NEWLINE_AUTO_RETURN)

	done := make(chan struct{})
	go func() {
		for {
			select {
			case <-done:
				return
			case <-time.After(250 * time.Millisecond):
			}
			if w, h, err := term.GetSize(int(out)); err == nil && (w != width || h != height) {
				width, height = w, h
				s.WindowChange(h, w)
			}
		}
	}()
	return func() {
		close(done)
		windows.SetConsoleMode(out, outMode)
		term.Restore(in, raw)
	}, nil
}

// consoleReader reads keys as UTF-8. os.Stdin would end the input at Ctrl+Z.
type consoleReader struct {
	console windows.Handle
	half    []uint16
	ready   []byte
}

func (r *consoleReader) Read(p []byte) (int, error) {
	for len(r.ready) == 0 {
		var keys [1024]uint16
		var n uint32
		if err := windows.ReadConsole(r.console, &keys[0], uint32(len(keys)), &n, nil); err != nil {
			return 0, err
		}
		r.add(keys[:n])
		if slices.Contains(keys[:n], '\r') {
			go letWindowsComeToFront()
		}
	}
	n := copy(p, r.ready)
	r.ready = r.ready[n:]
	return n, nil
}

// letWindowsComeToFront is for a program that Enter starts in the machine. The background vm.exe starts it, and
// that is not allowed to open a window in front of the terminal, but we are.
func letWindowsComeToFront() {
	const anyProgram = 0xffffffff
	for range 10 {
		user32.NewProc("AllowSetForegroundWindow").Call(anyProgram)
		time.Sleep(100 * time.Millisecond) // Any input takes it back, also that Enter goes up.
	}
}

func (r *consoleReader) add(keys []uint16) {
	keys = append(r.half, keys...)
	r.half = nil
	if n := len(keys); n > 0 && keys[n-1] >= 0xD800 && keys[n-1] < 0xDC00 {
		r.half = []uint16{keys[n-1]}
		keys = keys[:n-1]
	}
	r.ready = []byte(string(utf16.Decode(keys)))
}
