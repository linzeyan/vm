package main

import (
	"bytes"
	"cmp"
	"context"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"
)

// Machine is one virtual machine. Everything it owns is in its own folder.
type Machine struct {
	Name     string `json:"-"`
	System   string `json:"system"`
	User     string `json:"user"`
	CPUs     int    `json:"cpus"`
	MemoryMB int    `json:"memoryMB"`
	DiskGB   int    `json:"diskGB"`
	SSHPort  int    `json:"sshPort,omitzero"` // the port for logins of a machine that vm 0.3.3 or older made, until givePortUp
	Drive    string `json:"drive"`

	Ports map[int]int `json:"ports,omitzero"` // Windows to machine, only what the user added

	InitScript string `json:"initScript,omitempty"`
	InitDone   bool   `json:"initDone,omitzero"`

	Docker          bool `json:"docker,omitzero"`          // whether the user switched it on
	DockerInstalled bool `json:"dockerInstalled,omitzero"` // it stays when it is switched off

	// Kubernetes is whether its server runs here, for this machine alone or for the cluster that it belongs to.
	Kubernetes          bool   `json:"kubernetes,omitzero"`
	KubernetesInstalled bool   `json:"kubernetesInstalled,omitzero"` // for this machine alone
	KubernetesNodes     int    `json:"kubernetesNodes,omitzero"`     // how many containers are its nodes, 0 if the machine itself is the only one
	Cluster             string `json:"cluster,omitzero"`
	Node                int    `json:"node,omitzero"`           // its number in the network of all clusters, from 1 to 254
	Joined              bool   `json:"joined,omitzero"`         // whether k3s is set up in it
	Made                bool   `json:"madeForCluster,omitzero"` // and goes with it
}

const settingsFile = "vm.json"

var (
	validName = regexp.MustCompile(`^[a-z0-9]([a-z0-9-]{0,30}[a-z0-9])?$`)
	reserved  = regexp.MustCompile(`^(con|prn|aux|nul|com[0-9]|lpt[0-9])$`)
	validUser = regexp.MustCompile(`^[a-z_][a-z0-9_-]{0,31}$`)
)

const defaultUser = "dev"

// systemNames are the users and groups that one of the systems has already.
var systemNames = strings.Fields(`
	_apt _chrony _ssh abuild adm admin alpm audio audit backup bin cdrom chrony clock cron daemon dbus
	dhcpcd dialout dip disk empower fax floppy ftp games geoclue guest halt http input irc klogd kmem kvm
	list lock log lp lxd mail man mem messagebus netdev network news nobody nogroup ntp operator optical
	ping pipewire plugdev polkitd pollinate power printadmin proc proxy render rfkill root rpc rpcuser
	rtkit sasl scanner setroubleshoot sgx shadow shutdown smmsp src sshd sssd staff storage sudo sync sys
	systemd-coredump systemd-imds systemd-journal systemd-journal-remote systemd-network systemd-oom
	systemd-resolve systemd-timesync tape tcpdump trusted tss tty unbound usbmuxd users utempter utmp uucp
	uuidd video voice wheel www-data`)

func (m *Machine) path(name string) string {
	return filepath.Join(dataDir(), "machines", m.Name, name)
}

func checkName(name string) error {
	if !validName.MatchString(name) || reserved.MatchString(name) {
		return fmt.Errorf("%q cannot be a machine name: use a-z, 0-9 and -, at most 32 characters", name)
	}
	return nil
}

func checkUser(name string) error {
	if !validUser.MatchString(name) {
		return fmt.Errorf("%q cannot be a user name: use a-z, 0-9, _ and -, at most 32 characters, and begin with a letter", name)
	}
	if slices.Contains(systemNames, name) {
		return problemf("user", "%q cannot be the user name, Linux uses it itself", name)
	}
	return nil
}

func openMachine(name string) (*Machine, error) {
	if err := checkName(name); err != nil {
		return nil, err
	}
	if err := private(dataDir(), false); err != nil {
		return nil, err
	}
	m := &Machine{Name: name}
	err := m.load()
	if errors.Is(err, fs.ErrNotExist) {
		return nil, problemf("missing", "there is no machine called %s", name)
	}
	if err != nil {
		return nil, err
	}
	return m, nil
}

// checkFolder makes sure that this program can talk to QEMU, which listens at a socket in the folder.
func (m *Machine) checkFolder() error {
	const longest = 107 // Windows takes no more for a socket.
	if socket := m.path(qmpSocket); len(socket) > longest {
		return fmt.Errorf("%s is too long, %d bytes instead of at most %d: use a shorter name for the machine or for XDG_DATA_HOME", socket, len(socket), longest)
	}
	return nil
}

func (m *Machine) load() error {
	var wrong error
	for range 50 {
		b, err := os.ReadFile(m.path(settingsFile))
		if errors.Is(err, fs.ErrNotExist) {
			return err
		}
		saved := Machine{Name: m.Name, System: defaultSystem, User: defaultUser}
		if wrong = cmp.Or(err, json.Unmarshal(b, &saved)); wrong == nil {
			*m = saved
			return nil
		}
		time.Sleep(20 * time.Millisecond) // Another command may be in the middle of writing or deleting it.
	}
	return fmt.Errorf("%s: %w", m.path(settingsFile), wrong)
}

func machines() ([]*Machine, error) {
	files, err := filepath.Glob(filepath.Join(dataDir(), "machines", "*", settingsFile))
	if err != nil {
		return nil, err
	}
	all := make([]*Machine, 0, len(files))
	for _, f := range files {
		m, err := openMachine(filepath.Base(filepath.Dir(f)))
		if p, ok := errors.AsType[problem](err); ok && p.code == "missing" {
			continue // Another command has just deleted it.
		}
		if err != nil {
			return nil, err
		}
		all = append(all, m)
	}
	return all, nil
}

func (m *Machine) save() error {
	b, err := json.Marshal(m, jsontext.WithIndent("  "))
	if err != nil {
		return err
	}
	return os.WriteFile(m.path(settingsFile), b, 0o600)
}

func (m *Machine) create() error {
	system, err := findSystem(m.System)
	if err := cmp.Or(err, checkName(m.Name), checkUser(m.User), m.checkFolder()); err != nil {
		return err
	}
	if _, err := needQEMU(); err != nil {
		return err
	}
	if err := private(dataDir(), true); err != nil {
		return err
	}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		return err
	}
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	defer unlock()
	if _, err := os.Stat(m.path(settingsFile)); err == nil {
		return problemf("exists", "%s already exists, use another name: vm new NAME", m.Name)
	}

	image, err := system.download()
	if err != nil {
		return problemf("download", "%w", err)
	}
	if err := copyFile(image, m.path(diskFile)); err != nil {
		return err
	}
	if err := m.growDisk(m.DiskGB); err != nil {
		return err
	}
	if err := m.writeSeed(system.first); err != nil {
		return err
	}
	if m.Drive, err = newDrive(); err != nil {
		return err
	}
	return m.save()
}

// start boots the machine if it is off, and returns a connection when it is ready for use.
func (m *Machine) start() (*ssh.Client, error) {
	begin := time.Now()
	booted, err := m.powerOn()
	if err != nil {
		return nil, err
	}
	if booted {
		note := ""
		if m.emulated() {
			note = " without hardware virtualization, this will be slow"
		}
		tell("starting", "starting %s%s", m.Name, note)
	}
	client, err := m.waitForLogin()
	for tries := 0; errors.Is(err, errHangs) && tries < 3; tries++ {
		if err = m.restartHung(); err == nil {
			client, err = m.waitForLogin()
		}
	}
	if err != nil {
		return nil, err
	}
	if err := m.setUp(client); err != nil {
		tell("warning", "%s cannot use C:\\ and Windows programs: %v", m.Name, err)
	} else if booted && m.SSHPort != 0 {
		if err := m.givePortUp(); err != nil {
			tell("warning", "%s still has a port open for logins: %v", m.Name, err)
		}
	}
	if booted {
		tell("ready", "%s is ready after %.0f s", m.Name, time.Since(begin).Seconds())
	}
	return client, nil
}

// givePortUp ends the use of the port for logins. It is closed from the next start on.
func (m *Machine) givePortUp() error {
	without := *m
	without.SSHPort = 0
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	client, err := without.dial(ctx)
	if err != nil {
		return err
	}
	client.Close()
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	defer unlock()
	m.SSHPort = 0
	return m.save()
}

func (m *Machine) powerOn() (booted bool, err error) {
	unlock, err := m.lock()
	if err != nil {
		return false, err
	}
	defer unlock()
	if m.running() {
		return false, m.startHelper()
	}
	qemu, err := needQEMU()
	if err != nil {
		return false, err
	}
	m.compactOrWarn()
	if m.SSHPort != 0 && !portFree(m.SSHPort) {
		if m.SSHPort, err = freePort(); err != nil {
			return false, err
		}
		if err := m.save(); err != nil {
			return false, err
		}
	}
	if err := writeSSHConfig(); err != nil {
		tell("warning", "ssh and VS Code cannot find the machine: %v", err)
	}
	if err := m.launch(qemu); err != nil {
		return false, err
	}
	return true, m.startHelper()
}

func (m *Machine) waitForLogin() (*ssh.Client, error) {
	limit := 3 * time.Minute
	if m.emulated() {
		limit = 15 * time.Minute
	}
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	ctx, giveUp := context.WithCancelCause(ctx)
	defer giveUp(nil)
	go m.watchStart(ctx, giveUp)

	var last error
	for ctx.Err() == nil {
		client, err := m.dial(ctx)
		if err == nil {
			return client, nil
		}
		if ctx.Err() == nil {
			last = err
			time.Sleep(500 * time.Millisecond)
		}
	}
	if err := context.Cause(ctx); !errors.Is(err, context.DeadlineExceeded) {
		return nil, err
	}
	return nil, fmt.Errorf("%s is running but does not accept logins (%w), see %s", m.Name, last, m.path("serial.log"))
}

// watchStart ends the wait for a login when the machine cannot get there.
func (m *Machine) watchStart(ctx context.Context, giveUp context.CancelCauseFunc) {
	stopped := func() {
		giveUp(m.memoryOr(problemf("interrupted", "%s stopped while starting: %s", m.Name, m.qemuLog())))
	}
	qemu, err := m.openQEMU()
	if err != nil {
		stopped()
		return
	}
	defer windows.CloseHandle(qemu)
	alive := time.Now()
	for second := 1; ; second++ {
		state, _ := windows.WaitForSingleObject(qemu, 1000)
		switch {
		case ctx.Err() != nil:
			return
		case state != uint32(windows.WAIT_TIMEOUT):
			stopped()
			return
		case second%5 == 0 && m.diskFull():
			giveUp(problemf("disk full", "%s cannot write to its disk file and waits: make space on the disk of Windows and it goes on", m.Name))
		case second%5 == 0 && m.crashed():
			giveUp(fmt.Errorf("%w, see %s", errHangs, m.path("serial.log")))
		case m.emulated() || !m.waitsForCPU():
			alive = time.Now()
		case time.Since(alive) > 10*time.Second:
			giveUp(fmt.Errorf("%w, see %s", errHangs, m.path("serial.log")))
		}
	}
}

var errHangs = errors.New("the machine does not get through its start")

// waitsForCPU tells whether Linux is starting its other CPUs. That takes a moment, but rarely it never ends.
func (m *Machine) waitsForCPU() bool {
	b, _ := os.ReadFile(m.path("serial.log"))
	return bytes.HasSuffix(bytes.TrimSpace(b), []byte("Booting SMP configuration:"))
}

func (m *Machine) crashed() bool {
	b, _ := os.ReadFile(m.path("serial.log"))
	return bytes.Contains(b, []byte("Kernel panic - not syncing"))
}

func (m *Machine) restartHung() error {
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	defer unlock()
	if m.running() && !m.waitsForCPU() && !m.crashed() {
		return nil
	}
	tell("hangs", "%s hangs, starting it again", m.Name)
	if m.running() {
		if err := m.powerOff(true); err != nil {
			return err
		}
	}
	qemu, err := needQEMU()
	if err != nil {
		return err
	}
	if err := m.launch(qemu); err != nil {
		return err
	}
	return m.startHelper()
}

func (m *Machine) stop(force bool) error {
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	defer unlock()
	if !m.running() {
		return nil
	}
	if err := m.powerOff(force); err != nil || force {
		return err
	}
	m.compactOrWarn()
	return nil
}

func (m *Machine) remove() error {
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	if m.running() {
		if err := m.powerOff(true); err != nil {
			unlock()
			return err
		}
	}
	err = retry(func() error { return os.Remove(m.path(settingsFile)) })
	unlock()
	if err != nil {
		return err
	}
	if err := writeSSHConfig(); err != nil {
		return err
	}
	return retry(func() error { return os.RemoveAll(m.path("")) })
}

// lock keeps other vm commands away from the machine, and reads what they changed before.
func (m *Machine) lock() (func(), error) {
	unlock, err := waitForLock(m.path("lock"), m.Name)
	if err != nil {
		return nil, err
	}
	if err := m.load(); err != nil && !errors.Is(err, fs.ErrNotExist) {
		unlock()
		return nil, err
	}
	return unlock, nil
}

// lockFile waits until no other process holds path. Windows drops the lock when the process ends.
func lockFile(path string, wait time.Duration) (func(), error) {
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return nil, err
	}
	for begin := time.Now(); ; time.Sleep(100 * time.Millisecond) {
		h, err := windows.CreateFile(name, windows.GENERIC_WRITE, 0, nil, windows.OPEN_ALWAYS, windows.FILE_ATTRIBUTE_NORMAL, 0)
		if err == nil {
			return func() { windows.CloseHandle(h) }, nil
		}
		if !errors.Is(err, windows.ERROR_SHARING_VIOLATION) || time.Since(begin) > wait {
			return nil, &fs.PathError{Op: "lock", Path: path, Err: err}
		}
	}
}

func waitForLock(path, what string) (func(), error) {
	unlock, err := lockFile(path, time.Second)
	if errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		tell("waiting", "waiting for another vm command that is busy with %s", what)
		unlock, err = lockFile(path, 30*time.Minute)
	}
	if errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		return nil, problemf("busy", "another vm command is busy with %s", what)
	}
	return unlock, err
}

// retry gives virus scanners and exiting processes time to let go of a file.
func retry(f func() error) error {
	var err error
	for range 40 {
		if err = f(); err == nil {
			return nil
		}
		time.Sleep(250 * time.Millisecond)
	}
	return err
}

func freePort() (int, error) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	defer l.Close()
	return l.Addr().(*net.TCPAddr).Port, nil
}

func portFree(port int) bool {
	l, err := net.Listen("tcp", net.JoinHostPort("127.0.0.1", strconv.Itoa(port)))
	if err != nil {
		return false
	}
	return l.Close() == nil
}

func copyFile(from, to string) error {
	in, err := os.Open(from)
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := os.Create(to)
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}

func (m *Machine) qemuLog() string {
	b, _ := os.ReadFile(m.path("qemu.log"))
	return strings.TrimSpace(string(b))
}
