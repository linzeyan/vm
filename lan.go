package main

import (
	"bufio"
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"sync"
	"time"

	"vm/interop"
)

// lanSocket is where QEMU has the cable of the second network card, for a machine with a Node.
const lanSocket = "lan.sock"

// lanSlot is the PCI slot of that card.
const lanSlot = "10"

func lanLock() string { return filepath.Join(dataDir(), "lan.lock") }

func (m *Machine) lanAddress() string { return interop.LANAddress + strconv.Itoa(m.Node) }

func (m *Machine) lanCard() string { return fmt.Sprintf("%s%02x", interop.LANCard, m.Node) }

// plugIn gives a machine that is on its second network card.
func (m *Machine) plugIn() error {
	cable := map[string]any{
		"type": "stream", "id": "lan", "server": true, "addr": map[string]any{"type": "unix", "path": lanSocket},
	}
	if _, err := m.qmp("netdev_add", cable); err != nil {
		return err
	}
	_, err := m.qmp("device_add", map[string]any{"driver": "virtio-net-pci", "id": "lan-card", "netdev": "lan", "mac": m.lanCard(), "host_mtu": lanMTU, "addr": lanSlot})
	return err
}

// unplug takes that card away again, its number may soon be that of another machine.
func (m *Machine) unplug() error {
	if _, err := m.qmp("device_del", map[string]any{"id": "lan-card"}); err != nil {
		return err
	}
	for range 20 {
		all, err := m.qmp("qom-list", map[string]any{"path": "/machine/peripheral"})
		if err != nil {
			return err
		}
		if !bytes.Contains(all, []byte(`"lan-card"`)) {
			_, err = m.qmp("netdev_del", map[string]any{"id": "lan"})
			return err
		}
		time.Sleep(500 * time.Millisecond)
	}
	return errors.New("the network card for the cluster is still in use")
}

// lanMTU is how long a packet can be. Each one costs QEMU and us a few system calls, however long it is.
const lanMTU = 9000

// connectMachines passes on what the machines with a Node send to each other. The helper of one of them does it for all.
func (m *Machine) connectMachines() {
	var lan *lan
	for ; ; time.Sleep(time.Second) {
		if lan == nil {
			if now, err := openMachine(m.Name); err != nil || now.Node == 0 {
				continue
			}
			if _, err := lockFile(lanLock(), 0); err != nil {
				continue
			}
			lan = newLAN()
		}
		all, err := machines()
		if err != nil {
			continue
		}
		for _, m := range all {
			lan.follow(m)
		}
	}
}

// lan is an Ethernet switch. A frame comes behind its length in 4 bytes.
type lan struct {
	mu    sync.Mutex
	ports map[string]*lanPort  // by the name of the machine
	seen  map[[6]byte]*lanPort // by the address of a network card
}

type lanPort struct {
	cable net.Conn
	since time.Time   // when QEMU made its socket
	out   chan []byte // closed when the machine is gone
	gone  bool
}

func newLAN() *lan { return &lan{ports: map[string]*lanPort{}, seen: map[[6]byte]*lanPort{}} }

func (l *lan) port(name string) *lanPort {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.ports[name]
}

// follow connects a machine when it gets its card. The connection does not end when QEMU takes that away, its socket is gone then.
func (l *lan) follow(m *Machine) {
	var since time.Time
	if socket, err := os.Stat(m.path(lanSocket)); err == nil {
		since = socket.ModTime()
	}
	if p := l.port(m.Name); p != nil {
		if p.since.Equal(since) {
			return
		}
		l.leave(m.Name, p)
	}
	if m.Node == 0 || since.IsZero() {
		return
	}
	if c, err := net.DialTimeout("unix", m.path(lanSocket), time.Second); err == nil {
		l.join(m.Name, since, c)
	}
}

func (l *lan) join(name string, since time.Time, c net.Conn) {
	p := &lanPort{cable: c, since: since, out: make(chan []byte, 512)}
	l.mu.Lock()
	l.ports[name] = p
	l.mu.Unlock()
	go func() {
		to := bufio.NewWriterSize(c, 1<<18)
		for frame := range p.out {
			_, err := to.Write(frame)
			if err == nil && len(p.out) == 0 {
				err = to.Flush()
			}
			if err != nil {
				l.leave(name, p)
				return
			}
		}
	}()
	go func() {
		defer l.leave(name, p)
		for from := bufio.NewReaderSize(c, 1<<18); ; {
			frame, err := readFrame(from)
			if err != nil {
				return
			}
			l.pass(p, frame)
		}
	}()
}

func (l *lan) leave(name string, p *lanPort) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if p.gone {
		return
	}
	p.gone = true
	p.cable.Close()
	close(p.out)
	delete(l.ports, name)
	for card, at := range l.seen {
		if at == p {
			delete(l.seen, card)
		}
	}
}

const headOfFrame = 4 + 6 + 6 // its length, and the cards that it goes to and comes from

func readFrame(from *bufio.Reader) ([]byte, error) {
	const longest = 1 << 17
	head, err := from.Peek(4)
	if err != nil {
		return nil, err
	}
	length := binary.BigEndian.Uint32(head)
	if length < headOfFrame-4 || length > longest {
		return nil, fmt.Errorf("a frame of %d bytes", length)
	}
	frame := make([]byte, 4+length)
	_, err = io.ReadFull(from, frame)
	return frame, err
}

// pass drops what a machine cannot take fast enough, as a real switch does.
func (l *lan) pass(from *lanPort, frame []byte) {
	const toSeveral = 1
	l.mu.Lock()
	defer l.mu.Unlock()
	if from.gone {
		return
	}
	l.seen[[6]byte(frame[10:])] = from
	send := func(p *lanPort) {
		select {
		case p.out <- frame:
		default:
		}
	}
	if to := l.seen[[6]byte(frame[4:])]; to != nil && frame[4]&toSeveral == 0 {
		send(to)
		return
	}
	for _, p := range l.ports {
		if p != from {
			send(p)
		}
	}
}
