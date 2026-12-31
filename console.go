package main

import (
	"fmt"
	"io"
	"os"
	"os/exec"
	"sync"
	"unsafe"

	"golang.org/x/sys/windows"

	"vm/interop"
)

// Without this flag the console starts by clearing the screen.
const pseudoConsoleInheritCursor = 1

// runInConsole gives the program a console of its own that is shown in the terminal of the machine.
func runInConsole(conn *interop.Conn, start interop.Start) (uint32, error) {
	var keysOut, keysIn, screenOut, screenIn windows.Handle
	if err := windows.CreatePipe(&keysOut, &keysIn, nil, 0); err != nil {
		return 0, err
	}
	keys := os.NewFile(uintptr(keysIn), "keys")
	defer keys.Close()
	if err := windows.CreatePipe(&screenOut, &screenIn, nil, 0); err != nil {
		windows.CloseHandle(keysOut)
		return 0, err
	}
	screen := os.NewFile(uintptr(screenOut), "screen")
	defer screen.Close()

	var console windows.Handle
	err := windows.CreatePseudoConsole(coord(start.Size), keysOut, screenIn, pseudoConsoleInheritCursor, &console)
	windows.CloseHandle(keysOut)
	windows.CloseHandle(screenIn)
	if err != nil {
		return 0, fmt.Errorf("opening a console: %w", err)
	}
	var using sync.Mutex
	open := true
	closeConsole := func() {
		using.Lock()
		defer using.Unlock()
		if open {
			open = false
			windows.ClosePseudoConsole(console)
		}
	}
	shown := make(chan struct{})
	go func() {
		io.Copy(conn.Writer(interop.Stdout), screen)
		io.Copy(io.Discard, screen)
		close(shown)
	}()
	defer func() {
		closeConsole()
		<-shown
	}()

	process, err := startInConsole(console, start)
	if err != nil {
		return 0, err
	}
	defer windows.CloseHandle(process)
	go func() {
		forwardInput(conn, keys, func(size interop.Size) {
			using.Lock()
			defer using.Unlock()
			if open {
				windows.ResizePseudoConsole(console, coord(size))
			}
		})
		closeConsole()
	}()
	if _, err := windows.WaitForSingleObject(process, windows.INFINITE); err != nil {
		return 0, err
	}
	var code uint32
	return code, windows.GetExitCodeProcess(process, &code)
}

func coord(s interop.Size) windows.Coord {
	return windows.Coord{X: max(s.Columns, 1), Y: max(s.Rows, 1)}
}

func startInConsole(console windows.Handle, start interop.Start) (windows.Handle, error) {
	attributes, err := windows.NewProcThreadAttributeList(1)
	if err != nil {
		return 0, err
	}
	defer attributes.Delete()
	value := *(*unsafe.Pointer)(unsafe.Pointer(&console))
	if err := attributes.Update(windows.PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, value, unsafe.Sizeof(console)); err != nil {
		return 0, err
	}
	line, err := windows.UTF16PtrFromString(windows.ComposeCommandLine(append([]string{start.Path}, start.Args...)))
	if err != nil {
		return 0, err
	}
	path, err := windows.UTF16PtrFromString(start.Path)
	if err != nil {
		return 0, err
	}
	dir, err := windows.UTF16PtrFromString(start.Dir)
	if err != nil {
		return 0, err
	}
	var env []uint16
	for _, variable := range (&exec.Cmd{Env: start.Env}).Environ() {
		v, err := windows.UTF16FromString(variable)
		if err != nil {
			return 0, err
		}
		env = append(env, v...)
	}
	env = append(env, 0)
	startup := windows.StartupInfoEx{ProcThreadAttributeList: attributes.List()}
	startup.Cb = uint32(unsafe.Sizeof(startup))
	startup.Flags = windows.STARTF_USESTDHANDLES
	var info windows.ProcessInformation
	err = windows.CreateProcess(path, line, nil, nil, false, windows.EXTENDED_STARTUPINFO_PRESENT|windows.CREATE_UNICODE_ENVIRONMENT, &env[0], dir, &startup.StartupInfo, &info)
	if err != nil {
		return 0, fmt.Errorf("%s: %w", start.Path, err)
	}
	windows.CloseHandle(info.Thread)
	return info.Process, nil
}

// aloneInConsole tells whether the window closes when this program ends, as after a double click.
func aloneInConsole() bool {
	var pids [2]uint32
	n, _, _ := windows.NewLazySystemDLL("kernel32.dll").NewProc("GetConsoleProcessList").Call(uintptr(unsafe.Pointer(&pids[0])), uintptr(len(pids)))
	return n == 1
}
