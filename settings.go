package main

import (
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"time"
)

// settings is what the user decided for all machines.
type settings struct {
	QEMU       string `json:"qemu,omitempty"` // a folder, or downloadQEMU
	UpdatesOff bool   `json:"updatesOff,omitzero"`
}

func settingsPath() string { return filepath.Join(configDir(), "settings.json") }

func loadSettings() (settings, error) {
	if err := private(configDir(), false); err != nil {
		return settings{}, err
	}
	return readSettings()
}

func readSettings() (settings, error) {
	b, err := os.ReadFile(settingsPath())
	if errors.Is(err, fs.ErrNotExist) {
		return settings{}, nil
	}
	if err != nil {
		return settings{}, err
	}
	var s settings
	if err := json.Unmarshal(b, &s); err != nil {
		return settings{}, fmt.Errorf("%s: %w", settingsPath(), err)
	}
	return s, nil
}

func changeSettings(change func(*settings)) error {
	if err := private(configDir(), true); err != nil {
		return err
	}
	return editSettings(change)
}

func editSettings(change func(*settings)) error {
	unlock, err := lockFile(settingsPath()+".lock", 10*time.Second)
	if err != nil {
		return err
	}
	defer unlock()
	s, err := readSettings()
	if err != nil {
		return err
	}
	change(&s)
	b, err := json.Marshal(s, jsontext.WithIndent("  "))
	if err != nil {
		return err
	}
	part := settingsPath() + ".part"
	if err := writeToDisk(part, b); err != nil {
		return err
	}
	return retry(func() error { return os.Rename(part, settingsPath()) })
}

// writeToDisk returns when the content survives a power cut.
func writeToDisk(path string, content []byte) error {
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0o700)
	if err != nil {
		return err
	}
	defer f.Close()
	if _, err := f.Write(content); err != nil {
		return err
	}
	if err := f.Sync(); err != nil {
		return err
	}
	return f.Close()
}
