package main

import (
	"bytes"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"time"

	"golang.org/x/sys/windows"
)

// watch prints what "vm --json ls" does, on one line, each time something is different, until its input ends.
func watch() error {
	ended := make(chan struct{})
	go func() {
		io.Copy(io.Discard, os.Stdin)
		close(ended)
	}()
	w := watcher{qemus: map[string]*qemuSeen{}}
	var last []byte
	for failures := 0; ; {
		now, err := w.look()
		switch {
		case err == nil:
			failures = 0
			if bytes.Equal(now, last) {
				break
			}
			if _, err := fmt.Printf("%s\n", now); err != nil {
				return err
			}
			last = now
		case failures == 3:
			return err
		default:
			failures++
		}
		select {
		case <-ended:
			return nil
		case <-time.After(time.Second):
		}
	}
}

// watcher sees the machines from outside: each question to QEMU costs QEMU a handle.
type watcher struct {
	qemus map[string]*qemuSeen
}

// qemuSeen is a QEMU that runs a machine.
type qemuSeen struct {
	process windows.Handle
	worked  time.Duration // on its CPUs, until looked
	looked  time.Time

	cpus, memoryMB int // that it started with, 0 before it has answered
	full           bool
	askedIfFull    time.Time
}

// look returns the machines as JSON.
func (w *watcher) look() ([]byte, error) {
	machines, err := machines()
	if err != nil {
		return nil, err
	}
	all := make([]status, 0, len(machines))
	there := map[string]bool{}
	for _, m := range machines {
		s := m.outside()
		there[m.Name] = true
		if q := w.find(m); q != nil {
			q.describe(m, &s)
		} else {
			s.Ports = m.addedPorts()
		}
		m.markAdded(s.Ports)
		all = append(all, s)
	}
	for name, q := range w.qemus {
		if !there[name] {
			q.close()
			delete(w.qemus, name)
		}
	}
	return json.Marshal(all)
}

// find returns the QEMU of a machine, or nil if it is off.
func (w *watcher) find(m *Machine) *qemuSeen {
	if q := w.qemus[m.Name]; q != nil {
		if state, err := windows.WaitForSingleObject(q.process, 0); err == nil && state == uint32(windows.WAIT_TIMEOUT) {
			return q
		}
		q.close()
		delete(w.qemus, m.Name)
	}
	process, err := m.openQEMU()
	if err != nil {
		return nil
	}
	q := &qemuSeen{process: process, looked: time.Now()}
	q.worked, _ = cpuTime(process)
	w.qemus[m.Name] = q
	return q
}

// openQEMU opens the process that the machine was started as. Windows may have given its number to another one since.
func (m *Machine) openQEMU() (windows.Handle, error) {
	pid, err := m.pid()
	if err != nil {
		return 0, err
	}
	written, err := os.Stat(m.path("pid"))
	if err != nil {
		return 0, err
	}
	process, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION|windows.SYNCHRONIZE, false, uint32(pid))
	if err != nil {
		return 0, err
	}
	var created, exited, kernel, user windows.Filetime
	err = windows.GetProcessTimes(process, &created, &exited, &kernel, &user)
	if err == nil && exited == (windows.Filetime{}) && isQEMU(process) {
		if age := written.ModTime().Sub(time.Unix(0, created.Nanoseconds())); age > -time.Second && age < time.Minute {
			return process, nil
		}
	}
	windows.CloseHandle(process)
	return 0, errors.New("another program has the number of its QEMU now")
}

func isQEMU(process windows.Handle) bool {
	name := make([]uint16, windows.MAX_LONG_PATH)
	size := uint32(len(name))
	err := windows.QueryFullProcessImageName(process, 0, &name[0], &size)
	return err == nil && strings.EqualFold(filepath.Base(windows.UTF16ToString(name[:size])), qemuProgram)
}

func cpuTime(process windows.Handle) (time.Duration, error) {
	var created, exited, kernel, user windows.Filetime
	if err := windows.GetProcessTimes(process, &created, &exited, &kernel, &user); err != nil {
		return 0, err
	}
	ticks := func(t windows.Filetime) int64 { return int64(t.HighDateTime)<<32 | int64(t.LowDateTime) }
	return time.Duration(ticks(kernel)+ticks(user)) * 100, nil
}

func (q *qemuSeen) close() { windows.CloseHandle(q.process) }

func (q *qemuSeen) describe(m *Machine, s *status) {
	s.State, s.Ready, s.Drive = "running", m.ready(), m.drive()
	if worked, err := cpuTime(q.process); err == nil {
		now := time.Now()
		if passed := now.Sub(q.looked); passed > 0 {
			s.Load = min(100, int((worked-q.worked)*100/passed)/max(q.cpus, m.CPUs, 1))
		}
		q.worked, q.looked = worked, now
	}
	s.HeldMB, _ = workingSetMB(q.process)
	s.Ports, _ = m.readPorts()
	s.Names = m.hasNames()
	if q.cpus == 0 {
		if cpus, memoryMB, err := m.startedWith(); err == nil {
			q.cpus, q.memoryMB = cpus, memoryMB
		}
	}
	s.Resized = q.cpus != 0 && (q.cpus != m.CPUs || q.memoryMB != m.MemoryMB)
	if almostFull(m.path("")) {
		if time.Since(q.askedIfFull) > 5*time.Second {
			q.full, q.askedIfFull = m.diskFull(), time.Now()
		}
	} else {
		q.full = false
	}
	if q.full {
		s.State = "waiting for disk space"
	}
}

// almostFull tells whether a machine could have to wait for space on the disk of Windows.
func almostFull(dir string) bool {
	path, err := windows.UTF16PtrFromString(dir)
	if err != nil {
		return false
	}
	var free uint64
	return windows.GetDiskFreeSpaceEx(path, &free, nil, nil) == nil && free < 256<<20
}
