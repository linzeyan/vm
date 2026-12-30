// Command hidden runs a program on a desktop that nobody sees, saves pictures of its windows, and ends all of it:
//
//	hidden.exe FOLDER-FOR-PICTURES SECONDS PROGRAM ARGS...
//
// A file "stop" in the folder ends it earlier. vscode.py builds and uses it.
package main

import (
	"fmt"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

var user32, gdi32 = windows.NewLazySystemDLL("user32.dll"), windows.NewLazySystemDLL("gdi32.dll")

func must(err error) {
	if err != nil {
		fmt.Println(err)
		os.Exit(1)
	}
}

func main() {
	runtime.LockOSThread()
	dir := os.Args[1]
	seconds, err := strconv.Atoi(os.Args[2])
	must(err)
	name := windows.StringToUTF16Ptr(fmt.Sprintf("hidden %d", os.Getpid()))
	desktop, _, err := user32.NewProc("CreateDesktopW").Call(uintptr(unsafe.Pointer(name)), 0, 0, 0, 0x10000000, 0)
	if desktop == 0 {
		must(err)
	}
	if ok, _, err := user32.NewProc("SetThreadDesktop").Call(desktop); ok == 0 {
		must(err)
	}
	job, err := windows.CreateJobObject(nil, nil)
	must(err)
	limits := windows.JOBOBJECT_EXTENDED_LIMIT_INFORMATION{}
	limits.BasicLimitInformation.LimitFlags = windows.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
	_, err = windows.SetInformationJobObject(job, windows.JobObjectExtendedLimitInformation, uintptr(unsafe.Pointer(&limits)), uint32(unsafe.Sizeof(limits)))
	must(err)
	startup := windows.StartupInfo{Desktop: name}
	startup.Cb = uint32(unsafe.Sizeof(startup))
	var info windows.ProcessInformation
	must(windows.CreateProcess(nil, windows.StringToUTF16Ptr(windows.ComposeCommandLine(os.Args[3:])), nil, nil, false, windows.CREATE_SUSPENDED|windows.CREATE_NEW_CONSOLE, nil, nil, &startup, &info))
	must(windows.AssignProcessToJobObject(job, info.Process))
	_, err = windows.ResumeThread(info.Thread)
	must(err)
	last := map[windows.HWND]string{}
	look := windows.NewCallback(func(w windows.HWND, _ uintptr) uintptr {
		if !windows.IsWindowVisible(w) {
			return 1
		}
		var b [512]uint16
		user32.NewProc("GetWindowTextW").Call(uintptr(w), uintptr(unsafe.Pointer(&b[0])), uintptr(len(b)))
		title := windows.UTF16ToString(b[:])
		if title != "" && last[w] != title {
			last[w] = title
			fmt.Println(time.Now().Format("15:04:05"), "window:", title)
		}
		if title != "" {
			picture(w, filepath.Join(dir, fmt.Sprintf("window-%d.png", w)))
		}
		return 1
	})
	for end := time.Now().Add(time.Duration(seconds) * time.Second); time.Now().Before(end); time.Sleep(3 * time.Second) {
		windows.EnumWindows(look, nil)
		if _, err := os.Stat(filepath.Join(dir, "stop")); err == nil {
			break
		}
	}
	fmt.Println(time.Now().Format("15:04:05"), "ending all of it")
	windows.TerminateJobObject(job, 0)
}

func picture(w windows.HWND, path string) {
	var r struct{ left, top, right, bottom int32 }
	user32.NewProc("GetWindowRect").Call(uintptr(w), uintptr(unsafe.Pointer(&r)))
	width, height := int(r.right-r.left), int(r.bottom-r.top)
	if width <= 0 || height <= 0 {
		return
	}
	header := struct {
		size          uint32
		width, height int32
		planes, bits  uint16
		rest          [6]uint32
	}{40, int32(width), -int32(height), 1, 32, [6]uint32{}}
	var pixels *byte
	screen, _, _ := user32.NewProc("GetDC").Call(0)
	dc, _, _ := gdi32.NewProc("CreateCompatibleDC").Call(screen)
	bitmap, _, _ := gdi32.NewProc("CreateDIBSection").Call(screen, uintptr(unsafe.Pointer(&header)), 0, uintptr(unsafe.Pointer(&pixels)), 0, 0)
	if bitmap != 0 {
		gdi32.NewProc("SelectObject").Call(dc, bitmap)
		user32.NewProc("PrintWindow").Call(uintptr(w), dc, 2)
		img := image.NewRGBA(image.Rect(0, 0, width, height))
		copy(img.Pix, unsafe.Slice(pixels, len(img.Pix)))
		for i := 0; i < len(img.Pix); i += 4 {
			img.Pix[i], img.Pix[i+2], img.Pix[i+3] = img.Pix[i+2], img.Pix[i], 255
		}
		if f, err := os.Create(path); err == nil {
			png.Encode(f, img)
			f.Close()
		}
	}
	gdi32.NewProc("DeleteDC").Call(dc)
	gdi32.NewProc("DeleteObject").Call(bitmap)
	user32.NewProc("ReleaseDC").Call(0, screen)
}
