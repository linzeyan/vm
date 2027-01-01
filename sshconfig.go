package main

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// writeSSHConfig lets ssh.exe and VS Code connect to every machine as vm-NAME.
func writeSSHConfig() error {
	unlock, err := lockFile(filepath.Join(dataDir(), "ssh_config.lock"), 30*time.Second)
	if err != nil {
		return err
	}
	defer unlock()
	all, err := machines()
	if err != nil {
		return err
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	if err := private(configDir(), true); err != nil {
		return err
	}
	known := filepath.ToSlash(filepath.Join(configDir(), "known_hosts"))
	file := filepath.ToSlash(filepath.Join(dataDir(), "ssh_config"))
	var config, keys strings.Builder
	for _, m := range all {
		key, err := os.ReadFile(m.path(hostKey))
		if err != nil {
			return err
		}
		fmt.Fprintf(&keys, "vm-%s %s", m.Name, key)
		fmt.Fprintf(&config, `Host vm-%[1]s
  ProxyCommand "%[2]s" connect %[1]s
  User %[3]s
  IdentityFile "%[4]s"
  IdentitiesOnly yes
  UserKnownHostsFile "%[5]s"

`, m.Name, strings.ReplaceAll(filepath.ToSlash(exe), "%", "%%"), m.User, filepath.ToSlash(m.path(loginKey)), known)
	}
	if err := os.WriteFile(known, []byte(keys.String()), 0o600); err != nil {
		return err
	}
	if err := os.WriteFile(file, []byte(config.String()), 0o600); err != nil {
		return err
	}
	return includeInUserConfig(file)
}

// connect passes its input and output on to the SSH server in the machine. ssh.exe runs it for vm-NAME.
func (m *Machine) connect() error {
	c, err := m.reach(context.Background())
	if err != nil && !m.running() {
		return problemf("off", "%s is off", m.Name)
	}
	if err != nil {
		return err
	}
	defer c.Close()
	go func() {
		io.Copy(c, os.Stdin)
		c.(*net.TCPConn).CloseWrite()
	}()
	_, err = io.Copy(os.Stdout, c)
	return err
}

func includeInUserConfig(file string) error {
	user, err := os.UserHomeDir()
	if err != nil {
		return err
	}
	path := filepath.Join(user, ".ssh", "config")
	old, err := os.ReadFile(path)
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	before := fmt.Appendf(nil, "Include \"%s\"", file)
	line := before
	if letter, rest, ok := strings.Cut(file, ":"); ok {
		line = fmt.Appendf(before, " \"/%s%s\"", strings.ToLower(letter), rest)
	}
	if bytes.Contains(old, line) {
		return nil
	}
	if bytes.Contains(old, before) {
		return os.WriteFile(path, bytes.Replace(old, before, line, 1), 0o600)
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	bom := []byte("\xef\xbb\xbf")
	rest, hasBOM := bytes.CutPrefix(old, bom)
	if !hasBOM {
		bom = nil
	}
	return os.WriteFile(path, bytes.Join([][]byte{bom, line, []byte("\r\n\r\n"), rest}, nil), 0o600)
}
