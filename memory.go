package main

import (
	"fmt"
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

// returnable tells whether Windows would get memory back that Linux does not use.
func (u memoryUse) returnable() bool {
	return u.load1 < 0.2 && u.held > u.total-u.free+256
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
	qemu, err := windows.OpenProcess(windows.PROCESS_QUERY_INFORMATION|windows.PROCESS_VM_READ|windows.PROCESS_SET_QUOTA, false, uint32(pid))
	if err != nil {
		return err
	}
	defer windows.CloseHandle(qemu)

	command, kept := "look", 0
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
		if u.returnable() {
			if err := windows.SetProcessWorkingSetSizeEx(qemu, ^uintptr(0), ^uintptr(0), 0); err != nil {
				return err
			}
		}
		command = "look"
		if u.cacheIsIdle(kept) {
			command = "drop"
		}
	}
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
