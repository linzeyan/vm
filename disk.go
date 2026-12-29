package main

import (
	"encoding/json/v2"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"

	"golang.org/x/sys/windows"
)

const (
	diskFile = "disk.qcow2"
	gb       = 1 << 30
)

func (m *Machine) qemuImg(args ...string) ([]byte, error) {
	qemu, err := needQEMU()
	if err != nil {
		return nil, err
	}
	cmd := exec.Command(filepath.Join(qemu, qemuImgProgram), args...)
	cmd.Dir = m.path("")
	out, err := cmd.Output()
	if e, ok := errors.AsType[*exec.ExitError](err); ok {
		err = fmt.Errorf("qemu-img %s: %w: %s", args[0], err, e.Stderr)
	}
	return out, err
}

func (m *Machine) diskUsedGB() float64 {
	info, err := os.Stat(m.path(diskFile))
	if err != nil {
		return 0
	}
	return float64(info.Size()) / gb
}

// growDisk makes the disk bigger. A machine that is off grows its file system when it starts.
func (m *Machine) growDisk(toGB int) error {
	if !m.running() {
		_, err := m.qemuImg("resize", "-q", diskFile, strconv.Itoa(toGB)+"G")
		return err
	}
	_, err := m.qmp("block_resize", map[string]any{"device": "disk", "size": toGB * gb})
	return err
}

// growRoot does what cloud-init does at every start, because it knows where each system has its files.
const growRoot = "for step in growpart resizefs; do sudo cloud-init single --name $step --frequency always || exit; done"

func (m *Machine) growFileSystem() error {
	client, err := m.waitForLogin()
	if err != nil {
		return err
	}
	defer client.Close()
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	if out, err := s.CombinedOutput("sh -c " + quote(growRoot)); err != nil {
		return fmt.Errorf("the disk is bigger, but Linux uses the rest only after a restart: %w: %s", err, out)
	}
	return nil
}

// diskCheck is the size of a disk file, and what "qemu-img check" says is used of it.
type diskCheck struct {
	Size     int64 `json:"-"`
	Clusters int64 `json:"allocated-clusters"`
}

const clusterSize = 64 << 10

func (d diskCheck) used() int64 { return d.Clusters * clusterSize }

// waste is what a copy of the disk would save, or 0 when that is not worth the time it takes.
func (d diskCheck) waste() int64 {
	if waste := d.Size - d.used(); waste >= max(gb, d.used()/5) {
		return waste
	}
	return 0
}

// compact gives the space of deleted files back to Windows. The machine must be off.
func (m *Machine) compact() error {
	// This can wait until the machine starts, which gets QEMU if there is none.
	if qemu, err := findQEMU(); err != nil || qemu == "" {
		return err
	}
	const copied = "disk.new"
	if err := os.RemoveAll(m.path(copied)); err != nil {
		return err
	}
	out, err := m.qemuImg("check", "--output=json", diskFile)
	const onlyLeaks = 3
	if e, ok := errors.AsType[*exec.ExitError](err); ok && e.ExitCode() == onlyLeaks {
		err = nil
	}
	if err != nil {
		return err
	}
	file, err := os.Stat(m.path(diskFile))
	if err != nil {
		return err
	}
	disk := diskCheck{Size: file.Size()}
	if err := json.Unmarshal(out, &disk); err != nil {
		return err
	}
	if disk.waste() == 0 {
		return nil
	}
	folder, err := windows.UTF16PtrFromString(m.path(""))
	if err != nil {
		return err
	}
	var free uint64
	if err := windows.GetDiskFreeSpaceEx(folder, &free, nil, nil); err != nil {
		return err
	}
	if free < uint64(disk.used())+gb {
		return fmt.Errorf("%.1f GB of its disk file is unused, giving that back needs %.1f GB of free space first", float64(disk.waste())/gb, float64(disk.used())/gb+1)
	}
	tell("compacting", "giving %.1f GB of disk space back to Windows", float64(disk.waste())/gb)
	if _, err := m.qemuImg("convert", "-t", "writeback", "-O", "qcow2", diskFile, copied); err != nil {
		return errors.Join(err, os.Remove(m.path(copied)))
	}
	return retry(func() error { return os.Rename(m.path(copied), m.path(diskFile)) })
}

func (m *Machine) compactOrWarn() {
	if err := m.compact(); err != nil {
		tell("warning", "the disk file of %s cannot be made smaller: %v", m.Name, err)
	}
}
