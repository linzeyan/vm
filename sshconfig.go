package main

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

// writeSSHConfig lets ssh.exe and VS Code connect to every machine as vm-NAME.
func writeSSHConfig() error {
	all, err := machines()
	if err != nil {
		return err
	}
	slash := func(name string) string { return filepath.ToSlash(filepath.Join(dataDir(), name)) }
	var config, known strings.Builder
	for _, m := range all {
		key, err := os.ReadFile(m.path(hostKey))
		if err != nil {
			return err
		}
		fmt.Fprintf(&known, "vm-%s %s", m.Name, key)
		fmt.Fprintf(&config, `Host vm-%[1]s
  HostName 127.0.0.1
  Port %[2]d
  User %[3]s
  IdentityFile "%[4]s"
  IdentitiesOnly yes
  HostKeyAlias vm-%[1]s
  UserKnownHostsFile "%[5]s"

`, m.Name, m.SSHPort, m.User, filepath.ToSlash(m.path(loginKey)), slash("known_hosts"))
	}
	if err := os.WriteFile(slash("known_hosts"), []byte(known.String()), 0o600); err != nil {
		return err
	}
	if err := os.WriteFile(slash("ssh_config"), []byte(config.String()), 0o600); err != nil {
		return err
	}
	return includeInUserConfig(slash("ssh_config"))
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
	line := fmt.Appendf(nil, "Include \"%s\"", file)
	if bytes.Contains(old, line) {
		return nil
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
