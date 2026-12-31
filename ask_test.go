package main

import (
	"bytes"
	"errors"
	"fmt"
	"image"
	"image/png"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

var gdi32 = windows.NewLazySystemDLL("gdi32.dll")

// hiddenDesktop is where nobody sees the windows of a test.
type hiddenDesktop struct {
	t    *testing.T
	name string
}

func newHiddenDesktop(t *testing.T) hiddenDesktop {
	t.Helper()
	d := hiddenDesktop{t, fmt.Sprintf("vm test %d", os.Getpid())}
	const everything = 0x10000000
	desktop, _, err := user32.NewProc("CreateDesktopW").Call(uintptr(unsafe.Pointer(windows.StringToUTF16Ptr(d.name))), 0, 0, 0, everything, 0)
	if desktop == 0 {
		t.Fatal(err)
	}
	// This thread sees only the windows there from now on. Without unlocking, it ends with the test.
	runtime.LockOSThread()
	if ok, _, err := user32.NewProc("SetThreadDesktop").Call(desktop); ok == 0 {
		t.Fatal(err)
	}
	return d
}

// terminalProgram is a program in a terminal.
type terminalProgram struct {
	t       *testing.T
	process windows.Handle
	keys    *os.File
	mu      sync.Mutex
	screen  bytes.Buffer
}

func (p *terminalProgram) Write(b []byte) (int, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.screen.Write(b)
}

// start runs a program there in a terminal without a window: Windows Terminal would show its window to the user.
func (d hiddenDesktop) start(exe string, args ...string) *terminalProgram {
	d.t.Helper()
	p := &terminalProgram{t: d.t}
	var keysOut, keysIn, screenOut, screenIn, console windows.Handle
	attributes, err := windows.NewProcThreadAttributeList(1)
	if err := errors.Join(err, windows.CreatePipe(&keysOut, &keysIn, nil, 0), windows.CreatePipe(&screenOut, &screenIn, nil, 0),
		windows.CreatePseudoConsole(windows.Coord{X: 100, Y: 30}, keysOut, screenIn, 0, &console)); err != nil {
		d.t.Fatal(err)
	}
	windows.CloseHandle(keysOut)
	windows.CloseHandle(screenIn)
	p.keys = os.NewFile(uintptr(keysIn), "keys")
	screen := os.NewFile(uintptr(screenOut), "screen")
	go io.Copy(p, screen)

	startup := windows.StartupInfoEx{ProcThreadAttributeList: attributes.List()}
	startup.Cb = uint32(unsafe.Sizeof(startup))
	startup.Flags = windows.STARTF_USESTDHANDLES
	startup.Desktop = windows.StringToUTF16Ptr(d.name)
	line := windows.StringToUTF16Ptr(windows.ComposeCommandLine(append([]string{exe}, args...)))
	var info windows.ProcessInformation
	if err := errors.Join(attributes.Update(windows.PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, *(*unsafe.Pointer)(unsafe.Pointer(&console)), unsafe.Sizeof(console)),
		windows.CreateProcess(nil, line, nil, nil, false, windows.EXTENDED_STARTUPINFO_PRESENT, nil, nil, &startup.StartupInfo, &info)); err != nil {
		d.t.Fatal(err)
	}
	attributes.Delete()
	windows.CloseHandle(info.Thread)
	p.process = info.Process
	d.t.Cleanup(func() {
		windows.TerminateProcess(p.process, 1)
		windows.CloseHandle(p.process)
		windows.ClosePseudoConsole(console)
		p.keys.Close()
	})
	return p
}

func (p *terminalProgram) expect(text string) {
	p.t.Helper()
	var seen string
	for range 200 {
		p.mu.Lock()
		seen = p.screen.String()
		p.mu.Unlock()
		if strings.Contains(seen, text) {
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	p.t.Fatalf("no %q in %q", text, seen)
}

func (p *terminalProgram) exitCode() uint32 {
	p.t.Helper()
	if event, err := windows.WaitForSingleObject(p.process, 20_000); event != windows.WAIT_OBJECT_0 {
		p.t.Fatal("it is still running", err)
	}
	var code uint32
	if err := windows.GetExitCodeProcess(p.process, &code); err != nil {
		p.t.Fatal(err)
	}
	return code
}

// window waits for a dialog with this at the start of its title.
func (d hiddenDesktop) window(title string) windows.HWND {
	d.t.Helper()
	return d.windowOf("#32770", title)
}

func (d hiddenDesktop) windowOf(class, title string) windows.HWND {
	d.t.Helper()
	var seen []string
	var found windows.HWND
	look := windows.NewCallback(func(w windows.HWND, _ uintptr) uintptr {
		c, text := classOf(w), textOf(w)
		seen = append(seen, c+" "+text)
		if windows.IsWindowVisible(w) && c == class && strings.HasPrefix(text, title) {
			found = w
		}
		return 1
	})
	for range 200 {
		seen = nil
		windows.EnumWindows(look, nil)
		if found != 0 {
			time.Sleep(300 * time.Millisecond)
			return found
		}
		time.Sleep(50 * time.Millisecond)
	}
	d.t.Fatalf("no window %q, only %q", title, seen)
	return 0
}

func classOf(w windows.HWND) string {
	var b [64]uint16
	windows.GetClassName(w, &b[0], int32(len(b)))
	return windows.UTF16ToString(b[:])
}

func textOf(w windows.HWND) string {
	var b [256]uint16
	user32.NewProc("GetWindowTextW").Call(uintptr(w), uintptr(unsafe.Pointer(&b[0])), uintptr(len(b)))
	return windows.UTF16ToString(b[:])
}

const (
	setText     = 0xc
	command     = 0x111
	clickButton = 0x466 // TDM_CLICK_BUTTON
	ok          = 1
)

func post(w windows.HWND, message, a, b uintptr) {
	user32.NewProc("PostMessageW").Call(uintptr(w), message, a, b)
}

// screenshot is for people: the pictures are next to the test program.
func screenshot(t *testing.T, w windows.HWND, name string) {
	t.Helper()
	var r struct{ left, top, right, bottom int32 }
	user32.NewProc("GetWindowRect").Call(uintptr(w), uintptr(unsafe.Pointer(&r)))
	width, height := int(r.right-r.left), int(r.bottom-r.top)
	img := image.NewRGBA(image.Rect(0, 0, width, height))
	header := struct {
		size          uint32
		width, height int32
		planes, bits  uint16
		rest          [6]uint32
	}{40, int32(width), -int32(height), 1, 32, [6]uint32{}}
	var pixels *byte
	screen, _, _ := user32.NewProc("GetDC").Call(0)
	dc, _, _ := gdi32.NewProc("CreateCompatibleDC").Call(screen)
	bitmap, _, err := gdi32.NewProc("CreateDIBSection").Call(screen, uintptr(unsafe.Pointer(&header)), 0, uintptr(unsafe.Pointer(&pixels)), 0, 0)
	if bitmap == 0 {
		t.Fatal(err)
	}
	gdi32.NewProc("SelectObject").Call(dc, bitmap)
	for tries := 0; !slices.ContainsFunc(img.Pix, func(b byte) bool { return b != 0 }); tries++ {
		if tries == 100 {
			t.Fatalf("%s stays black", name)
		}
		time.Sleep(100 * time.Millisecond)
		const fullContent = 2
		user32.NewProc("PrintWindow").Call(uintptr(w), dc, fullContent)
		copy(img.Pix, unsafe.Slice(pixels, len(img.Pix)))
	}
	for p := range slices.Chunk(img.Pix, 4) {
		p[0], p[2], p[3] = p[2], p[0], 255
	}
	gdi32.NewProc("DeleteDC").Call(dc)
	gdi32.NewProc("DeleteObject").Call(bitmap)
	user32.NewProc("ReleaseDC").Call(0, screen)
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(filepath.Join(filepath.Dir(exe), name))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	if err := png.Encode(f, img); err != nil {
		t.Fatal(err)
	}
}

// What a new user sees after a double click on vm.exe.
func TestTheUserIsAskedForQEMU(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	file, content := needNewQEMU(t, "1")
	server.files["/download/linzeyan/vm/qemu-1/"+file] = content
	exe := vmProgram(t)
	own, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	writeFiles(t, own, qemuProgram, qemuImgProgram)
	// Without it, Windows complains before it shows any files.
	if err := os.Mkdir(filepath.Join(os.Getenv("USERPROFILE"), "Desktop"), 0o700); err != nil {
		t.Fatal(err)
	}
	d := newHiddenDesktop(t)
	const question, picker = "vm", "選擇 " + qemuProgram
	closed := func(p *terminalProgram, says string) {
		t.Helper()
		p.expect(says)
		p.expect("Press Enter to close this window")
		if _, err := p.keys.WriteString("\r"); err != nil {
			t.Fatal(err)
		}
		if code := p.exitCode(); code != 1 {
			t.Errorf("exit code %d", code)
		}
	}

	t.Log("cancel, also after a look at the files")
	p := d.start(exe)
	screenshot(t, d.window(question), "ask.png")
	post(d.window(question), clickButton, answerPath, 0)
	screenshot(t, d.window(picker), "ask-path.png")
	post(d.window(picker), command, answerCancel, 0)
	post(d.window(question), clickButton, answerCancel, 0)
	closed(p, "vm qemu download")
	nothingIsKept(t)
	if asked := server.requests(); len(asked) != 0 {
		t.Errorf("asked for %v", asked)
	}

	const noMachine = "create one with: vm new"
	t.Log("a path")
	p = d.start(exe)
	post(d.window(question), clickButton, answerPath, 0)
	files := d.window(picker)
	const nameField = 0x47c
	field, _, _ := user32.NewProc("GetDlgItem").Call(uintptr(files), nameField)
	user32.NewProc("SendMessageW").Call(field, setText, 0, uintptr(unsafe.Pointer(windows.StringToUTF16Ptr(filepath.Join(own, qemuProgram)))))
	post(files, command, ok, 0)
	closed(p, noMachine)
	if s, err := loadSettings(); err != nil || s.QEMU != own {
		t.Errorf("got %+v, %v, want %s", s, err, own)
	}
	closed(d.start(exe), noMachine)

	t.Log("download, after the folder is gone")
	if err := os.RemoveAll(own); err != nil {
		t.Fatal(err)
	}
	p = d.start(exe)
	post(d.window(question), clickButton, answerDownload, 0)
	closed(p, noMachine)
	if s, err := loadSettings(); err != nil || s.QEMU != downloadQEMU || len(lacks(unpackedQEMU())) != 0 {
		t.Errorf("got %+v, %v, %v", s, err, names(t, dataDir()))
	}
	closed(d.start(exe), noMachine)
}

// A window that nobody sees would hold up the program that started us for ever.
func TestProgramsAreNotAsked(t *testing.T) {
	useTempHome(t)
	newSite(t)
	needNewQEMU(t, "1")
	exe := vmProgram(t)
	d := newHiddenDesktop(t)
	for _, line := range [][]string{{exe, "--json"}, {exe, "--json", "new", "dev"}, {"cmd.exe", "/c", exe, "new", "dev", "<NUL"}} {
		p := d.start(line[0], line[1:]...)
		if code := p.exitCode(); code != 1 {
			t.Errorf("%q: exit code %d", line, code)
		}
		// The terminal breaks the line somewhere in the text.
		p.expect("QEMU is needed and not here yet")
	}
	nothingIsKept(t)
}
