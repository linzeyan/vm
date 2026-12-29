package main

import (
	"bytes"
	"fmt"
	"io"
	"os"
	"path/filepath"

	"golang.org/x/crypto/ssh"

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

// runInit runs the script in the machine, in the folder the script is in if the machine can see it.
func (m *Machine) runInit(client *ssh.Client, script *initScript, input *os.File, output io.Writer) error {
	s, err := client.NewSession()
	if err != nil {
		return err
	}
	defer s.Close()
	s.Stdin = bytes.NewReader(script.content)
	if err := s.Run("cat >/tmp/vm-init.sh"); err != nil {
		return fmt.Errorf("copying %s: %w", script.path, err)
	}

	log, err := os.Create(m.path("init.log"))
	if err != nil {
		return err
	}
	defer log.Close()
	command := "bash /tmp/vm-init.sh 2>&1"
	if dir, ok := interop.LinuxPath(filepath.Dir(script.path), m.drive()); ok {
		command = "cd " + quote(dir) + " && " + command
	}
	tell("init", "running %s", script.path)
	code, err := m.shell(client, command, input, io.MultiWriter(output, log))
	if err == nil && code != 0 {
		err = fmt.Errorf("it ended with exit code %d", code)
	}
	if err != nil {
		return problemf("init", "the init script failed: %w\n%s is kept. Fix the script and run: vm init %s %s\nOutput: %s",
			err, m.Name, m.Name, script.path, log.Name())
	}
	return nil
}
