package main

import (
	"context"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"golang.org/x/sys/windows"

	"vm/interop"
)

const (
	qmpSocket = "qmp.sock"
	sshSocket = "ssh.sock"
)

func (m *Machine) launch(qemu string) error {
	network := "user,model=virtio-net-pci"
	if m.SSHPort != 0 {
		network += fmt.Sprintf(",hostfwd=tcp:127.0.0.1:%d-:22", m.SSHPort)
	}
	cmd := exec.Command(filepath.Join(qemu, qemuProgram),
		"-name", m.Name, "-L", m.firmware(qemu),
		"-accel", "whpx", "-accel", "tcg,tb-size=256", "-cpu", "max",
		"-smp", strconv.Itoa(m.CPUs), "-m", strconv.Itoa(m.MemoryMB),
		"-object", "main-loop,id=main-loop,thread-pool-min=64",
		"-drive", "id=disk,if=virtio,file="+diskFile+",format=qcow2,discard=unmap,werror=stop",
		"-drive", "if=virtio,format=raw,read-only=on,file.driver=vvfat,file.dir=seed,file.label=cidata",
		"-nic", network,
		"-device", "virtio-serial-pci", "-device", "virtserialport,chardev=ssh,name="+interop.LineName,
		"-chardev", "socket,id=ssh,path="+sshSocket+",server=on,wait=off",
		"-display", "none", "-monitor", "none", "-serial", "file:serial.log",
		"-qmp", "unix:"+qmpSocket+",server=on,wait=off")
	if m.Node != 0 {
		cmd.Args = append(cmd.Args,
			"-netdev", "stream,id=lan,server=on,addr.type=unix,addr.path="+lanSocket,
			"-device", fmt.Sprintf("virtio-net-pci,id=lan-card,netdev=lan,mac=%s,host_mtu=%d,addr=%s", m.lanCard(), lanMTU, lanSlot))
	}
	cmd.Dir = m.path("")
	os.Remove(m.path(readyFile))
	if err := startDetached(cmd, windows.DETACHED_PROCESS, m.path("qemu.log")); err != nil {
		return err
	}
	exited := make(chan error, 1)
	go func() { exited <- cmd.Wait() }()
	if err := os.WriteFile(m.path("pid"), []byte(strconv.Itoa(cmd.Process.Pid)), 0o600); err != nil {
		cmd.Process.Kill()
		return err
	}
	for begin := time.Now(); !m.running(); {
		select {
		case err := <-exited:
			return m.memoryOr(fmt.Errorf("QEMU did not start (%w): %s", err, m.qemuLog()))
		case <-time.After(100 * time.Millisecond):
		}
		if time.Since(begin) > 30*time.Second {
			cmd.Process.Kill()
			return fmt.Errorf("QEMU does not respond: %s", m.qemuLog())
		}
	}
	return nil
}

// memoryOr explains why QEMU has ended if that was for lack of memory, which it may notice only after it answers.
func (m *Machine) memoryOr(err error) error {
	if strings.Contains(m.qemuLog(), "pc.ram") {
		return problemf("memory", "Windows has no %d MB of memory left to promise. Close some programs, or give the machine less: vm set %s --mem 1G", m.MemoryMB, m.Name)
	}
	return err
}

func (m *Machine) emulated() bool {
	return strings.Contains(m.qemuLog(), "falling back to tcg")
}

func (m *Machine) running() bool {
	c, err := net.DialTimeout("unix", m.path(qmpSocket), time.Second)
	if err != nil {
		return errors.Is(err, queueFull)
	}
	c.Close()
	return true
}

// queueFull is the error when others already wait to talk to QEMU, which serves one connection at a time.
const queueFull = windows.WSAENOBUFS

func (m *Machine) pid() (int, error) {
	b, err := os.ReadFile(m.path("pid"))
	if err != nil {
		return 0, err
	}
	return strconv.Atoi(string(b))
}

// powerOff returns when QEMU and the helper are gone. Without force Linux shuts down by itself first.
func (m *Machine) powerOff(force bool) error {
	pid, err := m.pid()
	if err != nil {
		return err
	}
	process, err := os.FindProcess(pid)
	if err != nil {
		return err
	}
	exited := make(chan struct{})
	go func() {
		process.Wait()
		close(exited)
	}()
	command := "system_powerdown"
	if force {
		command = "quit"
	}
	patience := 90 * time.Second
	if m.emulated() {
		patience = 5 * time.Minute
	}
	for begin := time.Now(); time.Since(begin) < patience; {
		if _, err := m.qmp(command, nil); err != nil && m.running() {
			return err
		}
		select {
		case <-exited:
			if unlock, err := lockFile(m.path(helperLock), 15*time.Second); err == nil {
				unlock()
			}
			return nil
		case <-time.After(5 * time.Second):
		}
	}
	return problemf("still on", "%s did not shut down in %.0f s, cut the power with: vm stop %s --force", m.Name, patience.Seconds(), m.Name)
}

// diskFull tells whether the machine stands still because Windows does not let it write to its disk file.
func (m *Machine) diskFull() bool {
	var state struct {
		Status string `json:"status"`
	}
	answer, err := m.qmp("query-status", nil)
	return err == nil && json.Unmarshal(answer, &state) == nil && state.Status == "io-error"
}

// goOnAfterDiskFull lets the machine try again until it can write.
func (m *Machine) goOnAfterDiskFull() {
	for range time.Tick(5 * time.Second) {
		m.goOnIfDiskFull()
	}
}

// goOnIfDiskFull asks QEMU only when Linux does not answer.
func (m *Machine) goOnIfDiskFull() {
	if t := lastAnswer.Load(); t != nil && time.Since(*t) < 5*time.Second {
		return
	}
	if m.diskFull() {
		_, err := m.qmp("cont", nil)
		logEnd("trying again to write to the disk file", err)
	}
}

// dialQEMU connects to one of the sockets that QEMU listens at, and waits while others are served.
func (m *Machine) dialQEMU(ctx context.Context, socket string) (net.Conn, error) {
	c, err := net.DialTimeout("unix", m.path(socket), time.Second)
	for errors.Is(err, queueFull) && ctx.Err() == nil {
		time.Sleep(20 * time.Millisecond)
		c, err = net.DialTimeout("unix", m.path(socket), time.Second)
	}
	return c, err
}

// qmp sends one command to QEMU: https://qemu.org/docs/master/interop/qmp-spec.html
func (m *Machine) qmp(command string, arguments map[string]any) (jsontext.Value, error) {
	request, err := json.Marshal(map[string]any{"execute": command, "arguments": arguments})
	if err != nil {
		return nil, err
	}
	end := time.Now().Add(5 * time.Second)
	ctx, cancel := context.WithDeadline(context.Background(), end)
	defer cancel()
	c, err := m.dialQEMU(ctx, qmpSocket)
	if err != nil {
		return nil, err
	}
	defer c.Close()
	c.SetDeadline(end)
	if _, err := fmt.Fprintf(c, "{\"execute\":\"qmp_capabilities\"}\n%s\n", request); err != nil {
		return nil, err
	}
	replies := jsontext.NewDecoder(c)
	for left := 2; ; {
		var reply struct {
			Return jsontext.Value `json:"return"`
			Error  struct {
				Desc string `json:"desc"`
			} `json:"error"`
		}
		err := json.UnmarshalDecode(replies, &reply)
		if errors.Is(err, io.EOF) && command == "quit" {
			return jsontext.Value("{}"), nil
		}
		if err != nil {
			return nil, fmt.Errorf("QEMU %s: %w", command, err)
		}
		if reply.Error.Desc != "" {
			return nil, fmt.Errorf("QEMU %s: %s", command, reply.Error.Desc)
		}
		if reply.Return != nil {
			left--
		}
		if left == 0 {
			return reply.Return, nil
		}
	}
}

// firmware is the folder with the BIOS, seen from the folder of the machine, which QEMU runs in.
func (m *Machine) firmware(qemu string) string {
	dir := filepath.Join(qemu, "share", "qemu")
	if near, err := filepath.Rel(m.path(""), dir); err == nil {
		return near
	}
	return dir
}
