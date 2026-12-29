package main

import (
	"bufio"
	"cmp"
	"crypto/rand"
	"errors"
	"fmt"
	"net"
	"net/http"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
	"unsafe"

	"github.com/pkg/sftp"
	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"

	"vm/interop"
)

const driveFile = "drive"

// drive is the disk of the machine as a drive of Windows. It stays while the connection comes and goes.
type drive struct {
	machine *Machine
	files   guestFiles

	mounting sync.Mutex
	letter   string // "V:", or empty
}

// connected makes the drive work with a new connection, and tells the machine its letter.
func (d *drive) connected(client *ssh.Client) error {
	files, err := sftp.NewClient(client)
	if err != nil {
		return err
	}
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	groups, err := s.Output("id -G")
	if err != nil {
		return err
	}
	d.files.groups.Store(strings.Fields(string(groups)))
	d.files.client.Store(files)
	d.mounting.Lock()
	defer d.mounting.Unlock()
	if d.letter == "" {
		if err := d.mount(); err != nil {
			return err
		}
	}
	f, err := files.Create(interop.DriveFile)
	if err != nil {
		return err
	}
	defer f.Close()
	_, err = f.Write([]byte(d.letter))
	return err
}

// followChanges makes Windows read a file again that changed in the machine. By itself it uses what it knows for a minute.
func (d *drive) followChanges(client *ssh.Client) error {
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	in, err := s.StdinPipe()
	if err != nil {
		return err
	}
	out, err := s.StdoutPipe()
	if err != nil {
		return err
	}
	program := installedVMRun()
	script := "until [ -x " + program + " ]; do sleep 1; done; exec " + program + " " + interop.Watch
	if err := s.Start("sh -c " + quote(script)); err != nil {
		return err
	}
	ended := make(chan struct{})
	defer close(ended)
	go func() {
		for {
			select {
			case line := <-d.files.used:
				fmt.Fprintln(in, line)
			case <-ended:
				return
			}
		}
	}()
	changes := bufio.NewScanner(out)
	for changes.Scan() {
		file, err := strconv.Unquote(changes.Text())
		if err != nil {
			return err
		}
		if path, ok := interop.WindowsPath(file, d.machine.drive()); ok {
			d.files.refreshing.Store(file)
			refresh(path)
			d.files.refreshing.Store("")
		}
	}
	return changes.Err()
}

func refresh(path string) {
	name := windows.StringToUTF16Ptr(path)
	attributes, err := windows.GetFileAttributes(name)
	if err != nil {
		return
	}
	err = windows.SetFileAttributes(name, attributes)
	if attributes&windows.FILE_ATTRIBUTE_DIRECTORY != 0 {
		tellExplorer(folderChanged, path)
		return
	}
	if err != nil {
		return
	}
	if info, err := os.Stat(path); err == nil && info.Size() < 1<<20 {
		if f, err := os.Open(path); err == nil {
			f.Close()
		}
	}
}

func (d *drive) mount() error {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return err
	}
	prefix := "/" + rand.Text() + "/" + d.machine.Name
	go http.Serve(l, d.files.handler(prefix))

	if err := startWebClient(); err != nil {
		return err
	}
	letter, err := d.machine.freeDrive()
	if err != nil {
		return err
	}
	share := fmt.Sprintf(`\\127.0.0.1@%d\DavWWWRoot%s`, l.Addr().(*net.TCPAddr).Port, strings.ReplaceAll(prefix, "/", `\`))
	forgetDriveNames(d.machine.Name)
	if err := nameDrive(share, d.machine.Name); err != nil {
		logEnd("naming the drive", err)
	}
	for tries := 1; ; tries++ {
		if err = connectDrive(letter, share); err == nil || tries == 20 || !d.machine.running() {
			break
		}
		time.Sleep(500 * time.Millisecond)
	}
	if err != nil {
		return fmt.Errorf("%s: %w", letter, err)
	}
	d.letter = letter
	tellExplorer(driveAdded, letter+`\`)
	return os.WriteFile(d.machine.path(driveFile), []byte(letter), 0o600)
}

func (d *drive) unmount() {
	d.mounting.Lock()
	defer d.mounting.Unlock()
	os.Remove(d.machine.path(driveFile))
	if d.letter != "" {
		disconnectDrive(d.letter)
		tellExplorer(driveRemoved, d.letter+`\`)
		forgetDriveNames(d.machine.Name)
		d.letter = ""
	}
}

// drive returns the letter that the machine has in Windows now, if any.
func (m *Machine) drive() string {
	b, _ := os.ReadFile(m.path(driveFile))
	return string(b)
}

// freeDrive returns the drive letter of the machine, or another one when Windows uses that for something else.
func (m *Machine) freeDrive() (string, error) {
	for _, letter := range slices.Concat([]string{cmp.Or(m.Drive, driveLetters[0])}, driveLetters) {
		remote := driveTarget(letter)
		if strings.HasPrefix(remote, `\\127.0.0.1@`) && strings.HasSuffix(remote, `\`+m.Name) {
			disconnectDrive(letter) // from a helper that was killed
			remote = ""
		}
		if remote == "" && windows.GetDriveType(windows.StringToUTF16Ptr(letter+`\`)) == windows.DRIVE_NO_ROOT_DIR {
			return letter, nil
		}
	}
	return "", errors.New("no drive letter is free")
}

var driveLetters = strings.Fields("V: W: X: Y: Z: U: T: S: R: Q: P: O: N: M: L: K: J: I: H: G: F: E: D:")

// newDrive picks the letter a new machine will have every time.
func newDrive() (string, error) {
	all, err := machines()
	if err != nil {
		return "", err
	}
	for _, letter := range driveLetters {
		if !slices.ContainsFunc(all, func(m *Machine) bool { return m.Drive == letter }) {
			return letter, nil
		}
	}
	return driveLetters[0], nil
}

var (
	mpr      = windows.NewLazySystemDLL("mpr.dll")
	advapi32 = windows.NewLazySystemDLL("advapi32.dll")
	shell32  = windows.NewLazySystemDLL("shell32.dll")
	user32   = windows.NewLazySystemDLL("user32.dll")
)

func connectDrive(letter, share string) error {
	const (
		disk      = 1
		temporary = 4
	)
	resource := struct {
		scope, kind, displayType, usage  uint32
		local, remote, comment, provider *uint16
	}{kind: disk, local: windows.StringToUTF16Ptr(letter), remote: windows.StringToUTF16Ptr(share)}
	code, _, _ := mpr.NewProc("WNetAddConnection2W").Call(uintptr(unsafe.Pointer(&resource)), 0, 0, temporary)
	if code != 0 {
		return syscall.Errno(code)
	}
	return nil
}

func disconnectDrive(letter string) {
	const evenWithOpenFiles = 1
	mpr.NewProc("WNetCancelConnection2W").Call(uintptr(unsafe.Pointer(windows.StringToUTF16Ptr(letter))), 0, evenWithOpenFiles)
}

// driveTarget returns the network folder behind a drive letter, or an empty string.
func driveTarget(letter string) string {
	name := make([]uint16, windows.MAX_LONG_PATH)
	size := uint32(len(name))
	code, _, _ := mpr.NewProc("WNetGetConnectionW").Call(uintptr(unsafe.Pointer(windows.StringToUTF16Ptr(letter))), uintptr(unsafe.Pointer(&name[0])), uintptr(unsafe.Pointer(&size)))
	if code != 0 {
		return ""
	}
	return windows.UTF16ToString(name)
}

const mountPoints = `Software\Microsoft\Windows\CurrentVersion\Explorer\MountPoints2`

// nameDrive makes Explorer show "NAME (V:)" instead of the whole address.
func nameDrive(share, name string) error {
	for _, address := range []string{share, strings.Replace(share, `\DavWWWRoot`, "", 1)} {
		k, _, err := registry.CreateKey(registry.CURRENT_USER, mountPoints+`\`+strings.ReplaceAll(address, `\`, "#"), registry.SET_VALUE)
		if err != nil {
			return err
		}
		defer k.Close()
		if err := k.SetStringValue("_LabelFromReg", name); err != nil {
			return err
		}
	}
	return nil
}

// forgetDriveNames removes what Explorer keeps for each address that the drive of this machine ever had.
func forgetDriveNames(name string) {
	k, err := registry.OpenKey(registry.CURRENT_USER, mountPoints, registry.ENUMERATE_SUB_KEYS)
	if err != nil {
		return
	}
	defer k.Close()
	keys, _ := k.ReadSubKeyNames(-1)
	for _, key := range keys {
		if strings.HasPrefix(key, "##127.0.0.1@") && strings.HasSuffix(key, "#"+name) {
			registry.DeleteKey(k, key)
		}
	}
}

const (
	driveRemoved  = 0x80
	driveAdded    = 0x100
	folderChanged = 0x1000
)

func tellExplorer(what uintptr, path string) {
	const (
		isPath = 0x5
		atOnce = 0x3000
	)
	shell32.NewProc("SHChangeNotify").Call(what, isPath|atOnce, uintptr(unsafe.Pointer(windows.StringToUTF16Ptr(path))), 0)
}

// startWebClient writes the event that makes Windows start its WebDAV service. Starting it directly needs admin rights.
func startWebClient() error {
	trigger := windows.GUID{Data1: 0x22b6d684, Data2: 0xfa63, Data3: 0x4578, Data4: [8]byte{0x87, 0xc9, 0xef, 0xfc, 0xbe, 0x66, 0x43, 0xc7}}
	var provider uint64
	if code, _, _ := advapi32.NewProc("EventRegister").Call(uintptr(unsafe.Pointer(&trigger)), 0, 0, uintptr(unsafe.Pointer(&provider))); code != 0 {
		return fmt.Errorf("starting the WebClient service: %w", syscall.Errno(code))
	}
	defer advapi32.NewProc("EventUnregister").Call(uintptr(provider))
	event := struct {
		id                              uint16
		version, channel, level, opcode uint8
		task                            uint16
		keyword                         uint64
	}{id: 1, level: 4}
	if code, _, _ := advapi32.NewProc("EventWrite").Call(uintptr(provider), uintptr(unsafe.Pointer(&event)), 0, 0); code != 0 {
		return fmt.Errorf("starting the WebClient service: %w", syscall.Errno(code))
	}
	return nil
}
