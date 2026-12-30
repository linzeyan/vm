package main

import (
	"bufio"
	"compress/gzip"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"os"
	"time"
	"unsafe"

	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"
)

// Answers every line with: load of 1 and 5 minutes, then total, free and cached memory in MB.
const reportMemory = `exec sudo sh -c '
while read -r command; do
	if [ "$command" = drop ]; then sync; echo 1 >/proc/sys/vm/drop_caches; fi
	awk "FILENAME ~ /loadavg/ { printf \"%s %s\", \$1, \$2; next }
		{ kb[\$1] = \$2 }
		END { printf \" %d %d %d\n\", kb[\"MemTotal:\"]/1024, kb[\"MemFree:\"]/1024, (kb[\"Cached:\"] + kb[\"Buffers:\"] - kb[\"Shmem:\"])/1024 }" /proc/loadavg /proc/meminfo
done'`

// memoryUse is what Linux says about its memory, and how much of ours it holds. All sizes are in MB.
type memoryUse struct {
	load1, load5             float64
	total, free, cache, held int
}

// surplus is what QEMU holds and Linux does not use.
func (u memoryUse) surplus() int {
	return u.held - (u.total - u.free)
}

func (u memoryUse) isIdle() bool { return u.load1 < 0.2 }

// reserve is how much of the memory that Linux does not use stays in QEMU after this time without work.
func (u memoryUse) reserve(idle time.Duration) int {
	if idle < time.Hour {
		return u.free * 3 / 10
	}
	return 0
}

// returnable tells whether Windows would get enough back to be worth it. left is what stayed the last time, without the reserve.
func (u memoryUse) returnable(idle time.Duration, left int) bool {
	return u.isIdle() && u.surplus()-u.reserve(idle) > max(left, 0)+256
}

// cacheIsIdle tells whether Linux should forget the files it read. kept is what it could not forget the last time.
func (u memoryUse) cacheIsIdle(kept int) bool {
	return u.load5 < 0.1 && u.cache > kept+256
}

// returnMemory gives memory the machine no longer uses back to Windows, until the connection ends.
func (m *Machine) returnMemory(client *ssh.Client) error {
	report, err := ask(client, reportMemory)
	if err != nil {
		return err
	}
	pid, err := m.pid()
	if err != nil {
		return err
	}
	qemu, err := windows.OpenProcess(windows.PROCESS_QUERY_INFORMATION|windows.PROCESS_VM_READ|windows.PROCESS_VM_OPERATION, false, uint32(pid))
	if err != nil {
		return err
	}
	defer windows.CloseHandle(qemu)

	command, kept, left, worked := "look", 0, 0, time.Now()
	for {
		time.Sleep(30 * time.Second)
		answer, err := report(command)
		if err != nil {
			return err
		}
		var u memoryUse
		if _, err := fmt.Sscan(answer, &u.load1, &u.load5, &u.total, &u.free, &u.cache); err != nil {
			return fmt.Errorf("%q: %w", answer, err)
		}
		if u.held, err = workingSetMB(qemu); err != nil {
			return err
		}
		if command == "drop" {
			kept = u.cache
		}
		if !u.isIdle() {
			worked = time.Now()
		}
		if idle := time.Since(worked); u.returnable(idle, left) {
			if err := returnFree(client, qemu, u.reserve(idle)); err != nil {
				return err
			}
			if u.held, err = workingSetMB(qemu); err != nil {
				return err
			}
			left = u.surplus() - u.reserve(idle)
		}
		command = "look"
		if u.cacheIsIdle(kept) {
			command = "drop"
		}
	}
}

// Takes the memory that is to stay, in MB, and tells which pages are free without it. At the end of the input it lets go.
const reportPages = `exec sudo sh -c '
f=$(mktemp -p /dev/shm) && exec 3>"$f" && rm "$f" && dd if=/dev/zero bs=1M count=%d status=none >&3 || exit
cat /proc/kpageflags | gzip
read -r _'`

// returnFree takes the memory that Linux does not use away from QEMU, but for a reserve in MB. What Linux uses stays, or
// it would stand still later.
func returnFree(client *ssh.Client, qemu windows.Handle, reserve int) error {
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	if _, err := s.StdinPipe(); err != nil {
		return err
	}
	packed, err := s.StdoutPipe()
	if err != nil {
		return err
	}
	s.Stderr = os.Stderr
	if err := s.Start(fmt.Sprintf(reportPages, reserve)); err != nil {
		return err
	}
	flags, err := gzip.NewReader(packed)
	if err != nil {
		return fmt.Errorf("asking which memory is free: %w", err)
	}
	flags.Multistream(false)
	parts, err := freeParts(flags)
	if err != nil {
		return err
	}
	base, err := biggestRegion(qemu)
	if err != nil {
		return err
	}
	for _, p := range parts {
		if err := takeAway(qemu, base+p.at, p.size); err != nil {
			return err
		}
	}
	return nil
}

// part is a piece of the memory of a machine, in bytes from its beginning.
type part struct{ at, size uintptr }

const (
	pageSize = 4096
	freePage = 1 << 10
)

// freeParts finds what Linux does not use in its /proc/kpageflags, which has 8 bytes for every page.
func freeParts(flags io.Reader) ([]part, error) {
	parts := []part{}
	r := bufio.NewReader(flags)
	for address := uintptr(0); ; address += pageSize {
		var b [8]byte
		if _, err := io.ReadFull(r, b[:]); errors.Is(err, io.EOF) {
			return parts, nil
		} else if err != nil {
			return nil, err
		}
		if binary.LittleEndian.Uint64(b[:])&freePage == 0 {
			continue
		}
		at := address
		if at >= 4*gb {
			at -= gb
		}
		if n := len(parts); n > 0 && parts[n-1].at+parts[n-1].size == at {
			parts[n-1].size += pageSize
		} else {
			parts = append(parts, part{at, pageSize})
		}
	}
}

// biggestRegion is where QEMU keeps the memory of the machine.
func biggestRegion(process windows.Handle) (uintptr, error) {
	var at, base, size uintptr
	for {
		var r windows.MemoryBasicInformation
		if windows.VirtualQueryEx(process, at, &r, unsafe.Sizeof(r)) != nil {
			break
		}
		if r.State == windows.MEM_COMMIT && r.RegionSize > size {
			base, size = r.BaseAddress, r.RegionSize
		}
		at = r.BaseAddress + r.RegionSize
	}
	if size < 256<<20 {
		return 0, errors.New("the memory of the machine is not to be found in QEMU")
	}
	return base, nil
}

var ntUnlockVirtualMemory = windows.NewLazySystemDLL("ntdll.dll").NewProc("NtUnlockVirtualMemory")

// takeAway gives a part of the memory of another process back to Windows, which keeps its content in the page file.
func takeAway(process windows.Handle, at, size uintptr) error {
	const ofProcess = 1
	status, _, _ := ntUnlockVirtualMemory.Call(uintptr(process), uintptr(unsafe.Pointer(&at)), uintptr(unsafe.Pointer(&size)), ofProcess)
	if s := windows.NTStatus(status); s != windows.STATUS_SUCCESS && s != windows.STATUS_NOT_LOCKED {
		return s
	}
	return nil
}

var getProcessMemoryInfo = windows.NewLazySystemDLL("kernel32.dll").NewProc("K32GetProcessMemoryInfo")

func workingSetMB(process windows.Handle) (int, error) {
	var counters struct {
		size, _       uint32
		_, workingSet uintptr
		_             [6]uintptr
	}
	counters.size = uint32(unsafe.Sizeof(counters))
	if ok, _, err := getProcessMemoryInfo.Call(uintptr(process), uintptr(unsafe.Pointer(&counters)), uintptr(counters.size)); ok == 0 {
		return 0, err
	}
	return int(counters.workingSet >> 20), nil
}
