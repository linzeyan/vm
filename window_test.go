package main

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

const closeWindow = 0x10

// windowBeside is a vm-gui.exe next to exe.
func windowBeside(t *testing.T, exe string) string {
	t.Helper()
	this, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	program := filepath.Join(filepath.Dir(exe), windowProgram)
	if err := copyFile(filepath.Join(filepath.Dir(this), windowProgram), program); errors.Is(err, os.ErrNotExist) {
		t.Skip("there is no vm-gui.exe next to this program")
	} else if err != nil {
		t.Fatal(err)
	}
	return program
}

// open starts a program without a console, where nobody sees it.
func (d hiddenDesktop) open(program string) windows.Handle {
	d.t.Helper()
	startup := windows.StartupInfo{Desktop: windows.StringToUTF16Ptr(d.name)}
	startup.Cb = uint32(unsafe.Sizeof(startup))
	var info windows.ProcessInformation
	if err := windows.CreateProcess(windows.StringToUTF16Ptr(program), nil, nil, nil, false, 0, nil, nil, &startup, &info); err != nil {
		d.t.Fatal(err)
	}
	windows.CloseHandle(info.Thread)
	d.t.Cleanup(func() {
		windows.TerminateProcess(info.Process, 1)
		windows.CloseHandle(info.Process)
	})
	return info.Process
}

func endsWell(t *testing.T, process windows.Handle) {
	t.Helper()
	if event, err := windows.WaitForSingleObject(process, 10000); event != windows.WAIT_OBJECT_0 {
		t.Fatal("it is still running", err)
	}
	var code uint32
	if err := windows.GetExitCodeProcess(process, &code); err != nil || code != 0 {
		t.Errorf("exit code %d, %v", code, err)
	}
}

// The other tests of the window, in gui, run without a Windows. These open the real vm-gui.exe, where nobody sees it.
func TestTheWindowOpensAndEnds(t *testing.T) {
	useTempHome(t)
	newSite(t)
	exe := vmProgram(t)
	program := windowBeside(t, exe)
	d := newHiddenDesktop(t)
	begin := time.Now()
	process := d.open(program)
	window := d.windowOf("Window Class", "vm")
	t.Logf("open after %d ms", time.Since(begin).Milliseconds())
	time.Sleep(2 * time.Second)
	screenshot(t, window, "window-empty.png")

	m := saved(t, "dev")
	m.started(t, running(t, filepath.Join(t.TempDir(), qemuProgram)))
	time.Sleep(3 * time.Second)
	screenshot(t, window, "window.png")

	const seconds = 10
	before, _ := cpuTime(process)
	time.Sleep(seconds * time.Second)
	after, _ := cpuTime(process)
	held, _ := workingSetMB(process)
	t.Logf("%.1f %% of a CPU while a machine is on, %d MB", (after-before).Seconds()/seconds*100, held)

	post(window, closeWindow, 0, 0)
	endsWell(t, process)
	// Windows does not delete a program that runs.
	if err := retry(func() error { return os.Remove(exe) }); err != nil {
		t.Errorf("vm watch goes on without the window: %v", err)
	}
}

// Without a taskbar on this desktop there is no icon, only the program that stays.
func TestTheProgramStaysAndShowsItsWindowAgain(t *testing.T) {
	useTempHome(t)
	newSite(t)
	program := windowBeside(t, vmProgram(t))
	d := newHiddenDesktop(t)
	first := d.open(program)
	window := d.windowOf("Window Class", "vm")
	endsWell(t, d.open(program))
	post(window, closeWindow, 0, 0)
	endsWell(t, first)

	if err := private(configDir(), true); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(configDir(), "window.json"), []byte(`{"tray":true}`), 0o600); err != nil {
		t.Fatal(err)
	}
	first = d.open(program)
	for range 2 {
		window = d.windowOf("Window Class", "vm")
		open, _ := workingSetMB(first)
		post(window, closeWindow, 0, 0)
		time.Sleep(time.Second)
		if windows.IsWindow(window) {
			t.Fatal("the window is still there")
		}
		if event, _ := windows.WaitForSingleObject(first, 0); event == windows.WAIT_OBJECT_0 {
			t.Fatal("the program ended with its window")
		}
		before, _ := cpuTime(first)
		time.Sleep(time.Second)
		after, _ := cpuTime(first)
		closed, _ := workingSetMB(first)
		t.Logf("%d MB with a window, %d MB without, which used the CPU for %d ms in 1 s", open, closed, (after - before).Milliseconds())
		endsWell(t, d.open(program))
	}
	d.windowOf("Window Class", "vm")
	behind, _, _ := user32.NewProc("FindWindowW").Call(uintptr(unsafe.Pointer(windows.StringToUTF16Ptr("vm-gui"))), 0)
	post(windows.HWND(behind), closeWindow, 0, 0)
	endsWell(t, first)
}
