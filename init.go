package main

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"time"

	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"

	"vm/interop"
)

type initScript struct {
	path    string
	content []byte
}

func readInitScript(path string) (*initScript, error) {
	abs, err := filepath.Abs(path)
	if err != nil {
		return nil, err
	}
	b, err := os.ReadFile(abs)
	if err != nil {
		return nil, err
	}
	return &initScript{abs, bytes.ReplaceAll(b, []byte("\r\n"), []byte("\n"))}, nil
}

// initLock is held as long as the script runs.
const initLock = "init.lock"

// beginInit remembers the script, so that it can run again when it fails or is cut off.
func (m *Machine) beginInit(script string) (end func(), err error) {
	end, err = lockFile(m.path(initLock), time.Second)
	if errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		return nil, problemf("busy", "the init script of %s is running already", m.Name)
	}
	if err != nil {
		return nil, err
	}
	return end, m.saveInit(script, false)
}

func (m *Machine) saveInit(script string, done bool) error {
	unlock, err := m.lock()
	if err != nil {
		return err
	}
	defer unlock()
	m.InitScript, m.InitDone = script, done
	return m.save()
}

// initState is what ls shows: nothing without a script, "running", "unfinished" or "done".
func (m *Machine) initState() string {
	if m.InitScript == "" {
		return ""
	}
	if m.InitDone {
		return "done"
	}
	f, err := os.Open(m.path(initLock))
	if errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		return "running"
	}
	f.Close()
	return "unfinished"
}

// initCommand waits for a run that went on in the machine after its vm.exe was gone.
const initCommand = `exec 9>/tmp/vm-init.lock
flock -n 9 || {
	echo "The last run has not ended in the machine yet, waiting for it."
	flock 9
	echo "It has ended, running the script from the start."
}
bash /tmp/vm-init.sh 2>&1 9>&-
exit`

func (m *Machine) remindOfInit() {
	if m.initState() == "unfinished" {
		tell("unfinished", "the init script of %s has not finished, run it again with: vm init %s", m.Name, m.Name)
	}
}

// runInit runs the script in the machine, in the folder the script is in if the machine can see it.
func (m *Machine) runInit(client *ssh.Client, script *initScript, input *os.File, output io.Writer) error {
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	s.Stdin = bytes.NewReader(script.content)
	if err := s.Run("rm -f /tmp/vm-init.sh; cat >/tmp/vm-init.sh"); err != nil {
		return fmt.Errorf("copying %s: %w", script.path, err)
	}

	log, err := os.Create(m.path("init.log"))
	if err != nil {
		return err
	}
	defer log.Close()
	command := "bash -c " + quote(initCommand)
	if dir, ok := interop.LinuxPath(filepath.Dir(script.path), m.drive()); ok {
		command = "cd " + quote(dir) + " && " + command
	}
	tell("init", "running %s", script.path)
	code, err := m.shell(client, command, input, io.MultiWriter(output, log))
	if err == nil && code != 0 {
		err = fmt.Errorf("it ended with exit code %d", code)
	}
	if err != nil {
		return problemf("init", "the init script failed: %w\n%s is kept. Run the script again with: vm init %s\nOutput: %s",
			err, m.Name, m.Name, log.Name())
	}
	return m.saveInit(script.path, true)
}
