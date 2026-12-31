package main

import (
	"encoding/json/v2"
	"errors"
	"flag"
	"fmt"
	"io"
	"runtime"
	"strconv"
	"strings"
)

// set changes the size of the machine. A bigger disk can be used at once, CPUs and memory when it starts again.
func (m *Machine) set(args []string) error {
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	defer unlock()

	want := *m
	flags, err := want.sizeFlags(args, m.DiskGB, nil)
	if err != nil {
		return err
	}
	if flags.NFlag() == 0 || flags.NArg() != 0 {
		return errUsage
	}

	running := m.running()
	grow := want.DiskGB > m.DiskGB
	if grow {
		if err := m.growDisk(want.DiskGB); err != nil {
			return err
		}
	}
	*m = want
	if err := m.save(); err != nil {
		return err
	}
	if grow && running {
		if err := m.growFileSystem(); err != nil {
			return err
		}
	}
	if asJSON {
		return nil
	}
	fmt.Printf("%s: %d CPU, %d MB memory, %d GB disk\n", m.Name, m.CPUs, m.MemoryMB, m.DiskGB)
	if running && m.resized() {
		tell("resized", "CPU and memory change when it starts again: vm stop %s, then vm start %s", m.Name, m.Name)
	}
	return nil
}

// smallestDiskGB is enough for every image, the biggest one has 5 GB.
const smallestDiskGB = 5

// sizeFlags sets the sizes of m to what args say, and for a new machine also its system, user and script.
func (m *Machine) sizeFlags(args []string, leastDiskGB int, script *string) (*flag.FlagSet, error) {
	flags := flag.NewFlagSet("", flag.ContinueOnError)
	flags.SetOutput(io.Discard)
	flags.IntVar(&m.CPUs, "cpu", m.CPUs, "")
	memory := flags.String("mem", strconv.Itoa(m.MemoryMB)+"M", "")
	disk := flags.String("disk", strconv.Itoa(m.DiskGB)+"G", "")
	if script != nil {
		flags.StringVar(script, "init", "", "")
		flags.StringVar(&m.System, "os", m.System, "")
		flags.StringVar(&m.User, "user", m.User, "")
	}
	if flags.Parse(args) != nil {
		return nil, errUsage
	}
	memoryMB, err := megabytes(*memory)
	if err != nil {
		return nil, err
	}
	diskMB, err := megabytes(*disk)
	if err != nil {
		return nil, err
	}
	m.MemoryMB, m.DiskGB = memoryMB, diskMB/1024
	switch {
	case m.CPUs < 1 || m.CPUs > runtime.NumCPU():
		return nil, fmt.Errorf("this computer has %d CPUs", runtime.NumCPU())
	case m.MemoryMB < 512:
		return nil, errors.New("a machine needs at least 512M of memory")
	case diskMB%1024 != 0:
		return nil, errors.New("the size of a disk must be in whole G")
	case m.DiskGB < leastDiskGB:
		return nil, fmt.Errorf("the disk needs at least %dG, it can only grow", leastDiskGB)
	}
	return flags, nil
}

// resized tells whether the machine is on with other CPUs or memory than it will have the next time.
func (m *Machine) resized() bool {
	cpus, memoryMB, err := m.startedWith()
	return err == nil && (cpus != m.CPUs || memoryMB != m.MemoryMB)
}

// startedWith asks QEMU how many CPUs and how much memory it gives the machine.
func (m *Machine) startedWith() (cpus, memoryMB int, err error) {
	var all []struct{}
	var memory struct {
		Bytes int `json:"base-memory"`
	}
	answer, err := m.qmp("query-cpus-fast", nil)
	if err == nil {
		err = json.Unmarshal(answer, &all)
	}
	if err != nil {
		return 0, 0, err
	}
	if answer, err = m.qmp("query-memory-size-summary", nil); err == nil {
		err = json.Unmarshal(answer, &memory)
	}
	return len(all), memory.Bytes >> 20, err
}

func megabytes(size string) (int, error) {
	upper := strings.TrimSuffix(strings.ToUpper(size), "B")
	unit := 1
	number, ok := strings.CutSuffix(upper, "M")
	if !ok {
		unit = 1024
		number, ok = strings.CutSuffix(upper, "G")
	}
	n, err := strconv.ParseUint(number, 10, 20)
	if !ok || err != nil {
		return 0, fmt.Errorf("%q is not a size, write it like 4G or 1536M", size)
	}
	return int(n) * unit, nil
}
