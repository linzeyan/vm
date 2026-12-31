package main

import (
	_ "embed"
	"encoding/binary"
	"encoding/json/v2"
	"errors"
	"fmt"
	"hash/crc32"
	"io"
	"net"
	"os"
	"os/exec"
	"strconv"
	"sync/atomic"
	"time"

	"golang.org/x/sys/windows"

	"vm/interop"
)

//go:embed build/vm-run
var vmRun []byte

const utf8CodePage = 65001

// installedVMRun returns where setUp installs vm-run in the machine.
func installedVMRun() string {
	return fmt.Sprintf("/usr/local/lib/vm-run-%08x", crc32.ChecksumIEEE(vmRun))
}

// serveRuns runs the Windows programs that the machine asks for, until the listener is closed.
func serveRuns(l net.Listener) {
	for {
		c, err := l.Accept()
		if err != nil {
			return
		}
		go func() {
			defer c.Close()
			conn := &interop.Conn{Conn: c}
			code, err := serveRun(conn)
			if err != nil {
				fmt.Fprintf(conn.Writer(interop.Stderr), "vm: %v\n", err)
				code = 126
			}
			conn.Send(interop.Exit, binary.BigEndian.AppendUint32(nil, code))
		}()
	}
}

func serveRun(conn *interop.Conn) (uint32, error) {
	kind, data, err := conn.Receive()
	if err != nil {
		return 0, err
	}
	var start interop.Start
	if kind != interop.Starting {
		return 0, errors.New("the first message is not a start")
	}
	if err := json.Unmarshal(data, &start); err != nil {
		return 0, err
	}

	if info, err := os.Stat(start.Dir); err != nil || !info.IsDir() {
		start.Dir = os.Getenv("SystemRoot")
	}
	start.Env = append(os.Environ(), start.Env...)
	if start.TTY {
		return runInConsole(conn, start)
	}
	return runWithPipes(conn, start)
}

func runWithPipes(conn *interop.Conn, start interop.Start) (uint32, error) {
	cmd := exec.Command(start.Path, start.Args...)
	cmd.Dir, cmd.Env = start.Dir, start.Env
	cmd.Stdout, cmd.Stderr = conn.Writer(interop.Stdout), conn.Writer(interop.Stderr)
	windows.SetConsoleCP(utf8CodePage)
	windows.SetConsoleOutputCP(utf8CodePage)
	cmd.WaitDelay = 2 * time.Second
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return 0, err
	}
	if err := cmd.Start(); err != nil {
		return 0, err
	}
	var ended atomic.Bool
	go func() {
		forwardInput(conn, stdin, nil)
		if !ended.Load() {
			exec.Command("taskkill.exe", "/T", "/F", "/PID", strconv.Itoa(cmd.Process.Pid)).Run()
		}
	}()
	err = cmd.Wait()
	ended.Store(true)
	if _, ok := errors.AsType[*exec.ExitError](err); err != nil && !ok && !errors.Is(err, exec.ErrWaitDelay) {
		return 0, err
	}
	return uint32(cmd.ProcessState.ExitCode()), nil
}

// forwardInput returns when the program in the machine is gone.
func forwardInput(conn *interop.Conn, stdin io.WriteCloser, resize func(interop.Size)) {
	for {
		kind, data, err := conn.Receive()
		if err != nil {
			return
		}
		switch kind {
		case interop.Stdin:
			stdin.Write(data)
		case interop.StdinEnd:
			stdin.Close()
		case interop.Resize:
			var size interop.Size
			if json.Unmarshal(data, &size) == nil && resize != nil {
				resize(size)
			}
		}
	}
}
