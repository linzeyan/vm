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

// The other tests of the window, in gui, run without a Windows. This one opens the real vm-gui.exe, where nobody sees it.
func TestTheWindowOpensAndEnds(t *testing.T) {
	useTempHome(t)
	newSite(t)
	this, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	exe := vmProgram(t)
	program := filepath.Join(filepath.Dir(exe), windowProgram)
	if err := copyFile(filepath.Join(filepath.Dir(this), windowProgram), program); errors.Is(err, os.ErrNotExist) {
		t.Skip("there is no vm-gui.exe next to this program")
	} else if err != nil {
		t.Fatal(err)
	}
	d := newHiddenDesktop(t)
	startup := windows.StartupInfo{Desktop: windows.StringToUTF16Ptr(d.name)}
	startup.Cb = uint32(unsafe.Sizeof(startup))
	var info windows.ProcessInformation
	begin := time.Now()
	if err := windows.CreateProcess(windows.StringToUTF16Ptr(program), nil, nil, nil, false, 0, nil, nil, &startup, &info); err != nil {
		t.Fatal(err)
	}
	windows.CloseHandle(info.Thread)
	defer windows.CloseHandle(info.Process)
	defer windows.TerminateProcess(info.Process, 1)
	window := d.windowOf("Window Class", "vm")
	t.Logf("open after %d ms", time.Since(begin).Milliseconds())
	time.Sleep(2 * time.Second)
	screenshot(t, window, "window-empty.png")

	m := saved(t, "dev")
	m.started(t, running(t, filepath.Join(t.TempDir(), qemuProgram)))
	time.Sleep(3 * time.Second)
	screenshot(t, window, "window.png")

	const seconds = 10
	before, _ := cpuTime(info.Process)
	time.Sleep(seconds * time.Second)
	after, _ := cpuTime(info.Process)
	held, _ := workingSetMB(info.Process)
	t.Logf("%.1f %% of a CPU while a machine is on, %d MB", (after-before).Seconds()/seconds*100, held)

	const closeWindow = 0x10
	post(window, closeWindow, 0, 0)
	if event, err := windows.WaitForSingleObject(info.Process, 5000); event != windows.WAIT_OBJECT_0 {
		t.Fatal("it is still running", err)
	}
	var code uint32
	if err := windows.GetExitCodeProcess(info.Process, &code); err != nil || code != 0 {
		t.Errorf("exit code %d, %v", code, err)
	}
	// Windows does not delete a program that runs.
	if err := retry(func() error { return os.Remove(exe) }); err != nil {
		t.Errorf("vm watch goes on without the window: %v", err)
	}
}
