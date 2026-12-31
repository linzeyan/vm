package main

import (
	"bufio"
	"bytes"
	"cmp"
	"context"
	_ "embed"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/pkg/sftp"
	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"

	"vm/interop"
)

var makeSocketFolder = fmt.Sprintf(`sudo install -d -o %d /run/vm && rm -f %s || exit
[ ! -e /sys/fs/selinux/enforce ] || sudo chcon -t user_tmp_t /run/vm`, guestUserID, interop.Socket)

const mountC = `
until [ -x /usr/bin/sshfs ]; do sleep 1; done
sudo umount -l /mnt/c 2>/dev/null
[ -e /dev/fuse ] || sudo modprobe fuse
sudo mkdir -p /mnt/c
exec sudo sshfs -f -o passive,sshfs_sync,dir_cache=no,attr_timeout=0,allow_other,uid=1000,gid=1000,umask=022 :/C:/ /mnt/c`

const helperLock = "helper.lock"

//go:embed setup.sh
var setupScript string

// startHelper leaves this program running in the background, for as long as the machine is on.
func (m *Machine) startHelper() error {
	unlock, err := lockFile(m.path(helperLock), 0)
	if errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		return nil
	}
	if err != nil {
		return err
	}
	unlock()
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	cmd := exec.Command(exe, "helper", m.Name)
	cmd.Dir = dataDir()
	return startDetached(cmd, windows.CREATE_NO_WINDOW, m.path("helper.log"))
}

// startDetached starts a program that goes on when this terminal is closed.
func startDetached(cmd *exec.Cmd, console uint32, logPath string) error {
	log, err := os.Create(logPath)
	if err != nil {
		return err
	}
	defer log.Close()
	cmd.Stdout, cmd.Stderr = log, log
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: console}
	return cmd.Start()
}

// help is what the background process does: it keeps C:\ mounted in the machine and runs Windows programs for it.
func (m *Machine) help() error {
	unlock, err := lockFile(m.path(helperLock), 0)
	if errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		return nil
	}
	if err != nil {
		return err
	}
	defer unlock()
	heedCtrlC()
	go m.goOnAfterDiskFull()
	go keepUpdated()
	go m.connectMachines()
	d := &drive{machine: m, files: guestFiles{used: make(chan string, 1000)}}
	for {
		for ; m.running(); time.Sleep(500 * time.Millisecond) {
			now, err := openMachine(m.Name)
			if err != nil {
				return err
			}
			client, err := now.dial(context.Background())
			if err != nil {
				continue
			}
			err = now.serve(client, d)
			client.Close()
			logEnd("the connection", err)
		}
		d.unmount()
		if !m.running() {
			return nil
		}
	}
}

// heedCtrlC undoes a setting that is passed on to every program we start: with it Ctrl+C does nothing.
func heedCtrlC() {
	windows.NewLazySystemDLL("kernel32.dll").NewProc("SetConsoleCtrlHandler").Call(0, 0)
}

// readyFile is there once the machine has let us in after it was started.
const readyFile = "ready"

func (m *Machine) ready() bool {
	_, err := os.Stat(m.path(readyFile))
	return err == nil || m.drive() != ""
}

func (m *Machine) serve(client *ssh.Client, d *drive) error {
	if err := os.WriteFile(m.path(readyFile), nil, 0o600); err != nil {
		return err
	}
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	if out, err := s.CombinedOutput("sh -c " + quote(makeSocketFolder)); err != nil {
		return fmt.Errorf("%w: %s", err, out)
	}
	l, err := client.ListenUnix(interop.Socket)
	if err != nil {
		return err
	}
	defer l.Close()
	go serveRuns(l)
	go func() {
		if err := d.connected(client); err != nil {
			logEnd("mounting the drive", err)
		}
	}()
	go func() { logEnd("following changes", d.followChanges(client)) }()
	go func() { logEnd("returning memory", m.returnMemory(client)) }()
	go func() { logEnd("forwarding ports", m.forwardPorts(client)) }()
	return shareC(client)
}

func logEnd(what string, err error) {
	fmt.Fprintf(os.Stderr, "%s %s ended: %v\n", time.Now().Format(time.DateTime), what, err)
}

// lastAnswer is when a script of ask gave its last answer. While QEMU stands still there are none.
var lastAnswer atomic.Pointer[time.Time]

// ask starts a script in the machine that answers every line it gets with one line.
func ask(client *ssh.Client, script string) (func(line string) (string, error), error) {
	s, err := client.NewSession()
	if err != nil {
		return nil, err
	}
	in, err := s.StdinPipe()
	if err != nil {
		return nil, err
	}
	out, err := s.StdoutPipe()
	if err != nil {
		return nil, err
	}
	s.Stderr = os.Stderr
	answers := bufio.NewScanner(out)
	return func(line string) (string, error) {
		if _, err := fmt.Fprintln(in, line); err != nil {
			return "", err
		}
		if !answers.Scan() {
			return "", cmp.Or(answers.Err(), io.EOF)
		}
		lastAnswer.Store(new(time.Now()))
		return answers.Text(), nil
	}, s.Start("sh -c " + quote(script))
}

// filesOnC is between sshfs and an SFTP server. It adds to the attributes of a file that it can be executed, and tries again
// to remove a folder that is still open: sshfs may ask for that before it asks to close the folder.
type filesOnC struct {
	io.WriteCloser
	writing  sync.Mutex
	in       *bufio.Reader
	left     int      // of the packet that is being read
	removing sync.Map // folders, by the number of the request
}

func newFilesOnC(in io.Reader, out io.WriteCloser) *filesOnC {
	const longestPacketWithPath = 1 << 13
	return &filesOnC{WriteCloser: out, in: bufio.NewReaderSize(in, longestPacketWithPath)}
}

func (c *filesOnC) Read(b []byte) (int, error) {
	if c.left == 0 {
		const rmdir, path = 15, 13 // SSH_FXP_RMDIR, and where the path begins: behind length, type, id and its own length
		head, err := c.in.Peek(9)
		if err != nil {
			return 0, err
		}
		c.left = 4 + int(binary.BigEndian.Uint32(head))
		if head[4] == rmdir {
			if packet, err := c.in.Peek(c.left); err == nil && len(packet) > path {
				c.removing.Store([4]byte(packet[5:]), filepath.FromSlash(strings.TrimPrefix(string(packet[path:]), "/")))
			}
		}
	}
	n, err := c.in.Read(b[:min(len(b), c.left)])
	c.left -= n
	return n, err
}

// Write gets one whole packet each time.
func (c *filesOnC) Write(b []byte) (int, error) {
	const status, attrs, mode = 101, 105, 24 // the mode is behind length, type, id, flags and size, this is its last byte
	switch b[4] {
	case attrs:
		b = bytes.Clone(b)
		b[mode] |= 0o111
	case status:
		id := [4]byte(b[5:])
		folder, ok := c.removing.LoadAndDelete(id)
		if ok && binary.BigEndian.Uint32(b[9:]) != 0 {
			answer := bytes.Clone(b)
			go func() {
				if removeEmpty(folder.(string)) {
					answer = append([]byte{0, 0, 0, 17, status}, id[:]...)
					answer = append(answer, make([]byte, 12)...) // no error, no message, no language
				}
				c.send(answer)
			}()
			return len(b), nil
		}
	}
	return c.send(b)
}

func (c *filesOnC) send(b []byte) (int, error) {
	c.writing.Lock()
	defer c.writing.Unlock()
	return c.WriteCloser.Write(b)
}

// removeEmpty gives whoever has the folder open a second to close it. It returns at once if there is something in the folder.
func removeEmpty(folder string) bool {
	for wait := 2 * time.Millisecond; wait < time.Second; wait *= 2 {
		if inside, err := os.ReadDir(folder); err != nil || len(inside) > 0 {
			return false
		}
		time.Sleep(wait)
		if os.Remove(folder) == nil {
			return true
		}
	}
	return false
}

// shareC mounts C:\ at /mnt/c and returns when the mount ends. The files go through the SSH connection, no port is opened.
func shareC(client *ssh.Client) error {
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	in, err := s.StdinPipe()
	if err != nil {
		return err
	}
	out, err := s.StdoutPipe()
	if err != nil {
		return err
	}
	s.Stderr = os.Stderr
	if err := s.Start("sh -c " + quote(mountC)); err != nil {
		return err
	}
	server, err := sftp.NewServer(newFilesOnC(out, in))
	if err != nil {
		return err
	}
	return errors.Join(server.Serve(), s.Wait())
}

// setUp installs what the machine needs to work with Windows, and waits until C:\ is there.
func (m *Machine) setUp(client *ssh.Client) error {
	signer, err := m.signer()
	if err != nil {
		return err
	}
	key := bytes.TrimSpace(ssh.MarshalAuthorizedKey(signer.PublicKey()))
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	s.Stdin = bytes.NewReader(vmRun)
	script := fmt.Sprintf("run=%s\nkey=\"%s\"\n%s", installedVMRun(), key, setupScript)
	if out, err := s.CombinedOutput("bash -c " + quote(script)); err != nil {
		return fmt.Errorf("%w: %s", err, strings.TrimSpace(string(out)))
	}
	return nil
}
