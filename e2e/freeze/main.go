// Command freeze finds out why machines stand still. It runs on Windows until it is stopped:
//
//	freeze.exe LOG MACHINE-FOLDER...
//
// It writes down which calls that QEMU needs are slow in all of Windows, and when a QEMU does no input or output for 3 s.
// Then it leaves a small dump of that QEMU next to LOG. stacks.py shows what its threads were doing.
//
// Build it in vm/ with: GOOS=windows GOARCH=amd64 go build -o build/freeze.exe ./e2e/freeze
package main

import (
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

var (
	kernel32 = windows.NewLazySystemDLL("kernel32.dll")
	ioCount  = kernel32.NewProc("GetProcessIoCounters")
	thread   = kernel32.NewProc("CreateThread")
	sleep    = kernel32.NewProc("Sleep")
	params   = windows.NewLazySystemDLL("iphlpapi.dll").NewProc("GetNetworkParams")
	dump     = windows.NewLazySystemDLL("dbghelp.dll").NewProc("MiniDumpWriteDump")
	mu       sync.Mutex
	out      *os.File
)

func say(format string, a ...any) {
	mu.Lock()
	defer mu.Unlock()
	fmt.Fprintf(out, "%s "+format+"\n", append([]any{time.Now().Format("01-02 15:04:05.000")}, a...)...)
}

// slow calls f again and again, and writes down the slow ones and the slowest of each 10 minutes.
func slow(name string, pause time.Duration, f func()) {
	var worst time.Duration
	since, n := time.Now(), 0
	for {
		t := time.Now()
		done := make(chan struct{})
		go func() {
			select {
			case <-done:
			case <-time.After(time.Second):
				say("%s has not returned for 1 s", name)
			}
		}()
		f()
		close(done)
		d := time.Since(t)
		n++
		worst = max(worst, d)
		if d > 200*time.Millisecond {
			say("%s took %v", name, d)
		}
		if time.Since(since) > 10*time.Minute {
			say("%s: %d calls, slowest %v", name, n, worst)
			since, n, worst = time.Now(), 0, 0
		}
		time.Sleep(pause)
	}
}

func watch(folder, log string) {
	name := filepath.Base(folder)
	for ; ; time.Sleep(5 * time.Second) {
		b, _ := os.ReadFile(filepath.Join(folder, "pid"))
		pid, _ := strconv.Atoi(strings.TrimSpace(string(b)))
		h, err := windows.OpenProcess(windows.PROCESS_QUERY_INFORMATION|windows.PROCESS_VM_READ|windows.PROCESS_DUP_HANDLE|windows.SYNCHRONIZE, false, uint32(pid))
		if err != nil {
			continue
		}
		say("%s is process %d", name, pid)
		last, since, dumps := uint64(0), time.Now(), 0
		for {
			if e, _ := windows.WaitForSingleObject(h, 500); e == windows.WAIT_OBJECT_0 {
				break
			}
			var c [6]uint64
			ioCount.Call(uintptr(h), uintptr(unsafe.Pointer(&c)))
			if now := c[0] + c[1] + c[2]; now != last {
				if d := time.Since(since); d > 2500*time.Millisecond {
					say("%s goes on after %v", name, d)
				}
				last, since, dumps = now, time.Now(), 0
				continue
			}
			if d := time.Since(since); d > time.Duration(3+7*dumps)*time.Second && dumps < 3 {
				path := fmt.Sprintf("%s-%s-%s.dmp", strings.TrimSuffix(log, ".log"), name, time.Now().Format("150405"))
				f, err := os.Create(path)
				if err != nil {
					say("%v", err)
					break
				}
				t := time.Now()
				ok, _, err := dump.Call(uintptr(h), uintptr(pid), f.Fd(), 0x1000, 0, 0, 0)
				f.Close()
				say("%s stands still for %v: %s %v %v in %v", name, d, filepath.Base(path), ok, err, time.Since(t))
				dumps++
			}
		}
		say("%s has ended", name)
		windows.CloseHandle(h)
	}
}

func main() {
	var err error
	if out, err = os.OpenFile(os.Args[1], os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o644); err != nil {
		panic(err)
	}
	say("begin")
	go slow("CreateThread", 50*time.Millisecond, func() {
		h, _, _ := thread.Call(0, 0, sleep.Addr(), 0, 0, 0)
		windows.WaitForSingleObject(windows.Handle(h), windows.INFINITE)
		windows.CloseHandle(windows.Handle(h))
	})
	go slow("GetNetworkParams", time.Second, func() {
		b, n := make([]byte, 1<<16), uint32(1<<16)
		params.Call(uintptr(unsafe.Pointer(&b[0])), uintptr(unsafe.Pointer(&n)))
	})
	go slow("GetAdaptersAddresses", time.Second, func() {
		b, n := make([]byte, 1<<18), uint32(1<<18)
		windows.GetAdaptersAddresses(windows.AF_UNSPEC, windows.GAA_FLAG_INCLUDE_PREFIX, 0, (*windows.IpAdapterAddresses)(unsafe.Pointer(&b[0])), &n)
	})
	go func() {
		for {
			t := time.Now()
			time.Sleep(time.Second)
			if d := time.Since(t); d > 2*time.Second {
				say("this program was away for %v", d)
			}
		}
	}()
	for _, folder := range os.Args[2:] {
		go watch(folder, os.Args[1])
	}
	select {}
}
