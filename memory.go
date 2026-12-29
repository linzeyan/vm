package main

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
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

// returnable tells whether Windows would get memory back that Linux does not use. left is what stayed the last time.
func (u memoryUse) returnable(left int) bool {
	return u.load1 < 0.2 && u.surplus() > max(left, 0)+256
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

	command, kept, left := "look", 0, 0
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
		if u.returnable(left) {
			if err := returnFree(client, qemu); err != nil {
				return err
			}
			if u.held, err = workingSetMB(qemu); err != nil {
				return err
			}
			left = u.surplus()
		}
		command = "look"
		if u.cacheIsIdle(kept) {
			command = "drop"
		}
	}
}

// returnFree takes the memory that Linux does not use away from QEMU. What Linux uses stays, or it would stand still later.
func returnFree(client *ssh.Client, qemu windows.Handle) error {
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	packed, err := s.Output("sudo gzip -c /proc/kpageflags")
	if err != nil {
		return fmt.Errorf("asking which memory is free: %w", err)
	}
	flags, err := gzip.NewReader(bytes.NewReader(packed))
	if err != nil {
		return err
	}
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
