//go:build linux

package main

import (
	"bufio"
	_ "embed"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"runtime"
	"syscall"
	"time"

	"vm/interop"
)

//go:embed login.sh
var installLogin string

// install makes this program the service that answers vm.exe. It runs as root.
func install() error {
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	cmd := exec.Command("/bin/sh", "-c", installLogin, exe)
	cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
	return cmd.Run()
}

// logins answers vm.exe for as long as the machine is on.
func logins() error {
	if err := joinLAN(); err != nil {
		fmt.Fprintln(os.Stderr, "vm:", err)
	}
	fd, err := syscall.Open(interop.Line, syscall.O_RDWR|syscall.O_CLOEXEC, 0)
	for err == syscall.ENOENT { // An older vm.exe has started the machine.
		time.Sleep(time.Second)
		fd, err = syscall.Open(interop.Line, syscall.O_RDWR|syscall.O_CLOEXEC, 0)
	}
	if err != nil {
		return fmt.Errorf("%s: %w", interop.Line, err)
	}
	return answer(os.NewFile(uintptr(fd), interop.Line), func(port string) {
		if err := login(port); err != nil {
			fmt.Fprintln(os.Stderr, "vm:", err)
		}
	})
}

// answer calls login with every port that comes through the line. A write waits until somebody is at the other end,
// a read ends when they are gone.
func answer(line io.ReadWriter, login func(port string)) error {
	for {
		if _, err := line.Write([]byte("\n")); err != nil {
			return err
		}
		for ports := bufio.NewScanner(line); ports.Scan(); {
			go login(ports.Text())
		}
	}
}

// login connects to vm.exe, which waits at the port, and lets the SSH server of the system talk to it.
func login(port string) error {
	address := net.JoinHostPort(interop.Windows, port)
	c, err := net.DialTimeout("tcp", address, 5*time.Second)
	for range 50 { // The network may not be up yet.
		if !errors.Is(err, syscall.ENETUNREACH) {
			break
		}
		time.Sleep(100 * time.Millisecond)
		c, err = net.DialTimeout("tcp", address, 5*time.Second)
	}
	if err != nil {
		return err
	}
	defer c.Close()
	if err := os.MkdirAll("/run/sshd", 0o755); err != nil {
		return err
	}
	windows := c.(*net.TCPConn)
	if _, err := os.Stat("/sys/fs/selinux/enforce"); err != nil {
		return startSSHD(windows)
	}
	runtime.LockOSThread() // It ends with this goroutine.
	ours, its, err := pairForSSHD()
	if err != nil {
		return err
	}
	defer ours.Close()
	err = startSSHD(its)
	its.Close()
	if err != nil {
		return err
	}
	return join(windows, ours)
}

func startSSHD(c *net.TCPConn) error {
	socket, err := c.File()
	if err != nil {
		return err
	}
	defer socket.Close()
	sshd := exec.Command("/usr/sbin/sshd", "-i", "-f", "/etc/vm/sshd_config")
	sshd.Stdin, sshd.Stdout, sshd.Stderr = socket, socket, os.Stderr
	sshd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := sshd.Start(); err != nil {
		return err
	}
	go sshd.Wait()
	return nil
}

// pairForSSHD makes the next program of this thread the system's SSH server in the eyes of SELinux, which lets nobody else
// log somebody in, and returns a connection with it, its end as that server would have accepted it.
func pairForSSHD() (ours, its *net.TCPConn, err error) {
	set := func(what, identity string) error {
		return os.WriteFile("/proc/thread-self/attr/"+what, []byte(identity), 0)
	}
	const sshd = "system_u:system_r:sshd_t:s0-s0:c0.c1023"
	if err := errors.Join(set("exec", sshd), set("sockcreate", sshd)); err != nil {
		return nil, nil, err
	}
	l, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		return nil, nil, err
	}
	defer l.Close()
	if err := set("sockcreate", "\n"); err != nil {
		return nil, nil, err
	}
	return pair(l)
}

// pair returns both ends of a new connection through l. Somebody else may be faster, they are turned away.
func pair(l *net.TCPListener) (from, to *net.TCPConn, err error) {
	from, err = net.DialTCP("tcp4", nil, l.Addr().(*net.TCPAddr))
	if err != nil {
		return nil, nil, err
	}
	for {
		to, err = l.AcceptTCP()
		if err != nil {
			from.Close()
			return nil, nil, err
		}
		if to.RemoteAddr().String() == from.LocalAddr().String() {
			return from, to, nil
		}
		to.Close()
	}
}

// join passes on what comes from either side until sshd is done.
func join(windows, sshd *net.TCPConn) error {
	go func() {
		io.Copy(sshd, windows)
		sshd.CloseWrite()
	}()
	_, err := io.Copy(windows, sshd)
	return err
}
