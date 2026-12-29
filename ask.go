package main

import (
	"encoding/binary"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	answerCancel   = 2 // IDCANCEL
	answerDownload = 100
	answerPath     = 101
)

// commonControls6 gets us the version of comctl32.dll that has TaskDialogIndirect.
const commonControls6 = `<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0"><dependency><dependentAssembly>
<assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="amd64" publicKeyToken="6595b64144ccf1df" language="*"/>
</dependentAssembly></dependency></assembly>`

// askForQEMU lets the user choose in a window. Its words are in Chinese because it is for people who may not use the
// command line.
func askForQEMU() (answer int, err error) {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	leave, err := useCommonControls6()
	if err != nil {
		return 0, err
	}
	defer leave()
	sharpOnEveryScreen()

	var pin runtime.Pinner
	defer pin.Unpin()
	text := func(s string) uint64 {
		p := windows.StringToUTF16Ptr(s)
		pin.Pin(p)
		return uint64(uintptr(unsafe.Pointer(p)))
	}
	_, file := neededQEMU()
	// These have no padding, which encoding/binary does not add either.
	type button struct {
		ID   int32
		Text uint64
	}
	buttons, err := binary.Append(nil, binary.LittleEndian, []button{
		{answerDownload, text("下載\n約 48 MB，解開後約 140 MB。不用安裝，只需要做一次")},
		{answerPath, text("設定路徑\n已經有 QEMU 了：選 " + qemuProgram + "，或下載好的 " + file)},
	})
	if err != nil {
		return 0, err
	}
	pin.Pin(&buttons[0])
	const (
		allowCancel     = 0x8
		commandLinks    = 0x10
		cancelButton    = 0x8
		informationIcon = 0xfffd
	)
	config := struct {
		Size                              uint32
		Parent, Instance                  uint64
		Flags, CommonButtons              uint32
		Title, Icon, Instruction, Content uint64
		ButtonCount                       uint32
		Buttons                           uint64
		DefaultButton                     int32
		RadioButtonCount                  uint32
		RadioButtons                      uint64
		DefaultRadioButton                int32
		Verification, Expanded            uint64
		ExpandedLabel, CollapsedLabel     uint64
		FooterIcon, Footer                uint64
		Callback, CallbackData            uint64
		Width                             uint32
	}{
		Flags: allowCancel | commandLinks, CommonButtons: cancelButton,
		Title: text("vm"), Icon: informationIcon,
		Instruction:   text("需要 QEMU 才能使用虛擬機"),
		Content:       text("vm 用 QEMU 來執行虛擬機，但在這台電腦上找不到。要怎麼取得？"),
		ButtonCount:   2,
		Buttons:       uint64(uintptr(unsafe.Pointer(&buttons[0]))),
		DefaultButton: answerDownload,
		Callback:      uint64(windows.NewCallback(keepOnTop)),
	}
	config.Size = uint32(binary.Size(config))
	b, err := binary.Append(nil, binary.LittleEndian, config)
	if err != nil {
		return 0, err
	}
	show := windows.NewLazyDLL("comctl32.dll").NewProc("TaskDialogIndirect")
	if err := show.Find(); err != nil {
		return 0, err
	}
	var pressed int32
	if r, _, _ := show.Call(uintptr(unsafe.Pointer(&b[0])), uintptr(unsafe.Pointer(&pressed)), 0, 0); r != 0 {
		return 0, fmt.Errorf("showing a window: %w", windows.Errno(r))
	}
	return int(pressed), nil
}

// keepOnTop makes sure that the window is seen although it does not belong to the terminal.
func keepOnTop(window, message, _, _, _ uintptr) uintptr {
	const (
		created        = 0
		topmost        = ^uintptr(0)
		noSize, noMove = 1, 2
	)
	if message == created {
		user32.NewProc("SetWindowPos").Call(window, topmost, 0, 0, 0, 0, noSize|noMove)
	}
	return 0
}

func sharpOnEveryScreen() {
	const perMonitorV2 = ^uintptr(3)
	if set := user32.NewProc("SetThreadDpiAwarenessContext"); set.Find() == nil {
		set.Call(perMonitorV2)
	}
}

// useCommonControls6 is for this thread, until leave is called.
func useCommonControls6() (leave func(), err error) {
	manifest := filepath.Join(os.TempDir(), fmt.Sprintf("vm-%d.manifest", os.Getpid()))
	if err := os.WriteFile(manifest, []byte(commonControls6), 0o600); err != nil {
		return nil, err
	}
	defer os.Remove(manifest)
	source, err := windows.UTF16PtrFromString(manifest)
	if err != nil {
		return nil, err
	}
	request := struct {
		size, flags          uint32
		source               *uint16
		architecture, locale uint16
		folder, resource     *uint16
		application          *uint16
		module               windows.Handle
	}{source: source}
	request.size = uint32(unsafe.Sizeof(request))
	kernel := windows.NewLazySystemDLL("kernel32.dll")
	context, _, err := kernel.NewProc("CreateActCtxW").Call(uintptr(unsafe.Pointer(&request)))
	if windows.Handle(context) == windows.InvalidHandle {
		return nil, err
	}
	release := func() { kernel.NewProc("ReleaseActCtx").Call(context) }
	var cookie uintptr
	if ok, _, err := kernel.NewProc("ActivateActCtx").Call(context, uintptr(unsafe.Pointer(&cookie))); ok == 0 {
		release()
		return nil, err
	}
	return func() {
		kernel.NewProc("DeactivateActCtx").Call(0, cookie)
		release()
	}, nil
}

// pickQEMU lets the user choose a file. It returns "" if they do not want to.
func pickQEMU() string {
	_, file := neededQEMU()
	filter, title := windows.StringToUTF16("QEMU"), windows.StringToUTF16("選擇 "+qemuProgram+" 或 "+file)
	filter = append(append(filter, windows.StringToUTF16(qemuProgram+";*.zip")...), 0)
	path := make([]uint16, 32<<10)
	const (
		hideReadOnly  = 0x4
		noChangeDir   = 0x8
		pathMustExist = 0x800
		fileMustExist = 0x1000
	)
	request := struct {
		size                  uint32
		owner, instance       uintptr
		filter, customFilter  *uint16
		customFilterLength    uint32
		filterIndex           uint32
		path                  *uint16
		pathLength            uint32
		name                  *uint16
		nameLength            uint32
		folder, title         *uint16
		flags                 uint32
		nameStart, extension  uint16
		defaultExtension      *uint16
		data, hook            uintptr
		template              *uint16
		reserved1             uintptr
		reserved2, flagsAgain uint32
	}{filter: &filter[0], path: &path[0], pathLength: uint32(len(path)), title: &title[0], flags: hideReadOnly | noChangeDir | pathMustExist | fileMustExist}
	request.size = uint32(unsafe.Sizeof(request))
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	sharpOnEveryScreen()
	windows.NewLazySystemDLL("comdlg32.dll").NewProc("GetOpenFileNameW").Call(uintptr(unsafe.Pointer(&request)))
	return windows.UTF16ToString(path)
}
