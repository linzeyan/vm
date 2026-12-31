// handles writes down how many handles of each type every QEMU has, whenever that changes, until its input ends.
// When one gets 200 more within 5 minutes, those of the registry not counted, it also writes what its handles are. ../watch.py starts it.
package main

import (
	"cmp"
	"errors"
	"fmt"
	"io"
	"maps"
	"net/netip"
	"os"
	"slices"
	"strings"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	jump   = 200
	window = 5 * time.Minute
	boot   = time.Minute
)

type sample struct {
	at    time.Time
	count int
}

type machine struct {
	since time.Time
	types map[string]int
	seen  []sample
}

func main() {
	go func() {
		io.Copy(io.Discard, os.Stdin)
		os.Exit(0)
	}()
	names, machines := typeNames(), map[uint32]*machine{}
	say("watching")
	for ; ; time.Sleep(5 * time.Second) {
		running, all := qemus(), allHandles()
		maps.DeleteFunc(machines, func(pid uint32, _ *machine) bool {
			ended := !slices.Contains(running, pid)
			if ended {
				say("QEMU %d ended", pid)
			}
			return ended
		})
		for _, pid := range running {
			m := machines[pid]
			if m == nil {
				m = &machine{since: time.Now()}
				machines[pid] = m
			}
			m.look(pid, all[pid], names)
		}
	}
}

func say(format string, args ...any) {
	fmt.Println(time.Now().Format(time.DateTime), fmt.Sprintf(format, args...))
}

func (m *machine) look(pid uint32, handles []entry, names map[uint16]string) {
	types := map[string]int{}
	for _, h := range handles {
		types[names[h.kind]]++
	}
	var changes []string
	for _, name := range slices.Sorted(maps.Keys(names)) {
		if d := types[names[name]] - m.types[names[name]]; d != 0 {
			changes = append(changes, fmt.Sprintf("%s%+d", names[name], d))
		}
	}
	m.types = types
	if changes != nil {
		say("QEMU %d has %d: %s", pid, len(handles), strings.Join(changes, " "))
	}

	count, now := len(handles)-types["Key"], time.Now()
	if now.Sub(m.since) < boot {
		return
	}
	m.seen = slices.DeleteFunc(append(m.seen, sample{now, count}), func(s sample) bool { return now.Sub(s.at) > window })
	least := slices.MinFunc(m.seen, func(a, b sample) int { return cmp.Compare(a.count, b.count) })
	if more := count - least.count; more >= jump {
		say("JUMP: QEMU %d got %d more within %.0f s. Most of its %d are: %s", pid, more, now.Sub(least.at).Seconds(), len(handles), describe(pid, handles, names))
		m.seen = []sample{{now, count}}
	}
}

func qemus() []uint32 {
	snapshot, err := windows.CreateToolhelp32Snapshot(windows.TH32CS_SNAPPROCESS, 0)
	if err != nil {
		panic(err)
	}
	defer windows.CloseHandle(snapshot)
	pids := []uint32{}
	p := windows.ProcessEntry32{Size: uint32(unsafe.Sizeof(windows.ProcessEntry32{}))}
	for err := windows.Process32First(snapshot, &p); err == nil; err = windows.Process32Next(snapshot, &p) {
		if strings.HasPrefix(windows.UTF16ToString(p.ExeFile[:]), "qemu-system-") {
			pids = append(pids, p.ProcessID)
		}
	}
	return pids
}

// describe counts the handles that are the same thing, and names the most frequent ones.
func describe(pid uint32, handles []entry, names map[uint16]string) string {
	qemu, err := windows.OpenProcess(windows.PROCESS_DUP_HANDLE, false, pid)
	if err != nil {
		return err.Error()
	}
	defer windows.CloseHandle(qemu)
	count := map[string]int{}
	for _, h := range handles {
		count[names[h.kind]+" "+object(qemu, windows.Handle(h.handle))]++
	}
	most := slices.SortedFunc(maps.Keys(count), func(a, b string) int { return cmp.Or(count[b]-count[a], strings.Compare(a, b)) })
	for i, what := range most {
		most[i] = fmt.Sprintf("%d %s", count[what], what)
	}
	return strings.Join(most[:min(len(most), 8)], ", ")
}

func object(qemu, h windows.Handle) string {
	var own windows.Handle
	if err := windows.DuplicateHandle(qemu, h, windows.CurrentProcess(), &own, 0, false, windows.DUPLICATE_SAME_ACCESS); err != nil {
		return err.Error()
	}
	// Windows can wait forever for the name of a pipe that is in use.
	answer := make(chan string, 1)
	go func() {
		defer windows.CloseHandle(own)
		b := make([]byte, 1<<16)
		if status, _, _ := ntQueryObject.Call(uintptr(own), 1, uintptr(unsafe.Pointer(&b[0])), uintptr(len(b)), 0); status != 0 {
			answer <- windows.NTStatus(uint32(status)).Error()
			return
		}
		name := (*windows.NTUnicodeString)(unsafe.Pointer(&b[0])).String()
		if name == `\Device\Afd` {
			name = socket(own)
		}
		answer <- name
	}()
	select {
	case name := <-answer:
		return name
	case <-time.After(time.Second):
		return "that does not tell its name"
	}
}

func socket(s windows.Handle) string {
	const soType = 0x1008
	what := "socket"
	if kind, err := windows.GetsockoptInt(s, windows.SOL_SOCKET, soType); err == nil {
		what = map[int]string{windows.SOCK_STREAM: "stream socket", windows.SOCK_DGRAM: "datagram socket"}[kind]
	}
	peer, err := windows.Getpeername(s)
	if errors.Is(err, windows.WSAENOTCONN) {
		return what + " without a connection"
	}
	if err != nil {
		return what + ": " + err.Error()
	}
	switch peer := peer.(type) {
	case *windows.SockaddrInet4:
		return what + " to " + netip.AddrPortFrom(netip.AddrFrom4(peer.Addr), uint16(peer.Port)).String()
	case *windows.SockaddrInet6:
		return what + " to " + netip.AddrPortFrom(netip.AddrFrom16(peer.Addr), uint16(peer.Port)).String()
	case *windows.SockaddrUnix:
		return what + " to an AF_UNIX path"
	}
	return what
}

type entry struct {
	object, pid, handle uintptr
	access              uint32
	trace, kind         uint16
	attributes, _       uint32
}

var ntQueryObject = windows.NewLazySystemDLL("ntdll.dll").NewProc("NtQueryObject")

func query(call func(b []byte, n *uint32) error) []byte {
	b, n := make([]byte, 1<<20), uint32(0)
	for {
		err := call(b, &n)
		if err == nil {
			return b
		}
		if err != windows.STATUS_INFO_LENGTH_MISMATCH && err != windows.STATUS_BUFFER_OVERFLOW {
			panic(err)
		}
		b = make([]byte, max(len(b)*2, int(n)+1<<16))
	}
}

func typeNames() map[uint16]string {
	b := query(func(b []byte, n *uint32) error {
		if s, _, _ := ntQueryObject.Call(0, 3, uintptr(unsafe.Pointer(&b[0])), uintptr(len(b)), uintptr(unsafe.Pointer(n))); s != 0 {
			return windows.NTStatus(uint32(s))
		}
		return nil
	})
	names, at := map[uint16]string{}, 8
	for range *(*uint32)(unsafe.Pointer(&b[0])) {
		name := (*windows.NTUnicodeString)(unsafe.Pointer(&b[at]))
		names[uint16(b[at+90])] = name.String()
		at = (at + 104 + int(name.MaximumLength) + 7) &^ 7
	}
	return names
}

func allHandles() map[uint32][]entry {
	b := query(func(b []byte, n *uint32) error {
		return windows.NtQuerySystemInformation(windows.SystemExtendedHandleInformation, unsafe.Pointer(&b[0]), uint32(len(b)), n)
	})
	all := map[uint32][]entry{}
	for _, e := range unsafe.Slice((*entry)(unsafe.Pointer(&b[16])), *(*uintptr)(unsafe.Pointer(&b[0]))) {
		all[uint32(e.pid)] = append(all[uint32(e.pid)], e)
	}
	return all
}
