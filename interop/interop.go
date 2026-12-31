// Package interop is what the machine and Windows say to each other to run a Windows program from Linux.
//
// The program in the machine sends one Start. After that both sides send what the Kind values list, until Windows sends Exit.
package interop

import (
	"encoding/binary"
	"encoding/json/v2"
	"fmt"
	"io"
	"net"
	"sync"
)

// Socket is in the machine. SSH forwards it to Windows.
const Socket = "/run/vm/run.sock"

// DriveFile is in the machine. It holds the letter that the disk of the machine has in Windows, like "V:".
const DriveFile = "/run/vm/drive"

// Watch makes vm-run read lines from its input, each with what Windows did and the quoted name of a file.
// It prints the names of those that change later.
const Watch = "--watch"

// Install makes vm-run install itself as the service that answers at the Line.
const Install = "--install"

// ShowFiles makes vm-run print Files: what is at a path, for the process with that number. A container has files of its own.
const ShowFiles = "--files"

// JoinLAN makes vm-run give a network card that was plugged in its address.
const JoinLAN = "--lan"

// A network card that leads to other machines ends with the number of its machine, and so does its address.
const (
	LANCard    = "52:54:00:76:6d:"
	LANAddress = "198.19.0."
)

// Files is a folder with what is in it, or a file.
type Files struct {
	Path    string  `json:"path"`
	Folder  bool    `json:"folder"`
	Entries []File  `json:"entries"`
	Bytes   int64   `json:"bytes"`
	Text    *string `json:"text"` // the first MostText of a file, or null for a folder and what is not text
}

const MostText = 1 << 20

type File struct {
	Name    string `json:"name"`
	Kind    string `json:"kind"` // of what a link leads to
	To      string `json:"to"`   // where a link leads
	Bytes   int64  `json:"bytes"`
	Changed int64  `json:"changed"` // Unix time
}

const (
	AFolder = "folder"
	AFile   = "file"
	Neither = "other"
)

// Line is in the machine, a serial line to vm.exe. Through it vm.exe sends a port for each login, one on every line, and
// the machine connects to that port of Windows.
const Line = "/dev/virtio-ports/" + LineName

const LineName = "vm"

// Windows is the address that the localhost of Windows has in the machine.
const Windows = "10.0.2.2"

const (
	Read    = "read"
	Listed  = "listed" // a folder, which can stay open in a window
	Written = "written"
)

type Kind byte

const (
	Starting Kind = iota + 1 // Start
	Stdin
	StdinEnd
	Resize // Size
	Stdout
	Stderr
	Exit // the exit code, 4 bytes
)

// Start has only Windows paths.
type Start struct {
	Path string   `json:"path"`
	Args []string `json:"args"`
	Env  []string `json:"env"` // NAME=value, besides what the program gets anyway
	Dir  string   `json:"dir"`
	TTY  bool     `json:"tty"`
	Size Size     `json:"size"`
}

type Size struct {
	Columns int16 `json:"columns"`
	Rows    int16 `json:"rows"`
}

const maxMessage = 1 << 20

type Conn struct {
	net.Conn
	sending sync.Mutex
}

func (c *Conn) Send(k Kind, data []byte) error {
	c.sending.Lock()
	defer c.sending.Unlock()
	head := binary.BigEndian.AppendUint32([]byte{byte(k)}, uint32(len(data)))
	_, err := (&net.Buffers{head, data}).WriteTo(c.Conn)
	return err
}

func (c *Conn) SendValue(k Kind, v any) error {
	b, err := json.Marshal(v)
	if err != nil {
		return err
	}
	return c.Send(k, b)
}

func (c *Conn) Receive() (Kind, []byte, error) {
	var head [5]byte
	if _, err := io.ReadFull(c.Conn, head[:]); err != nil {
		return 0, nil, err
	}
	n := binary.BigEndian.Uint32(head[1:])
	if n > maxMessage {
		return 0, nil, fmt.Errorf("a message of %d bytes is too long", n)
	}
	data := make([]byte, n)
	_, err := io.ReadFull(c.Conn, data)
	return Kind(head[0]), data, err
}

// Writer sends everything written to it as messages of kind k.
func (c *Conn) Writer(k Kind) io.Writer {
	return writer{c, k}
}

type writer struct {
	conn *Conn
	kind Kind
}

func (w writer) Write(b []byte) (int, error) {
	done := 0
	for done < len(b) {
		part := b[done:min(len(b), done+maxMessage)]
		if err := w.conn.Send(w.kind, part); err != nil {
			return done, err
		}
		done += len(part)
	}
	return done, nil
}
