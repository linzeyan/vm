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

// sshdOfSystemd is there where SELinux lets only systemd start an SSH server that can log somebody in.
const sshdOfSystemd = "/run/vm-login.sock"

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
	if sshd, err := net.Dial("unix", sshdOfSystemd); err == nil {
		return join(c.(*net.TCPConn), sshd.(*net.UnixConn))
	}
	socket, err := c.(*net.TCPConn).File()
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

// join passes on what comes from either side until sshd is done.
func join(windows *net.TCPConn, sshd *net.UnixConn) error {
	defer sshd.Close()
	go func() {
		io.Copy(sshd, windows)
		sshd.CloseWrite()
	}()
	_, err := io.Copy(windows, sshd)
	return err
}
