//go:build linux

package main

import (
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"vm/interop"
)

func write(t *testing.T, name, content string) {
	t.Helper()
	if err := os.WriteFile(name, []byte(content), 0o600); err != nil {
		t.Fatal(err)
	}
}

// Explorer keeps a folder open for hours, and shows only what we tell it.
func TestAnOpenFolderIsWatchedForLong(t *testing.T) {
	w := watcher{files: map[string]*watched{}}
	begin := time.Now()
	dir := t.TempDir()
	file := filepath.Join(dir, "file")
	write(t, file, "1")
	w.use(interop.Listed, dir, begin)
	w.use(interop.Read, file, begin)

	write(t, file, "12")
	if got := w.changes(begin.Add(time.Minute)); !slices.Equal(got, []string{file}) {
		t.Errorf("after a minute: %q", got)
	}
	w.changes(begin.Add(2 * time.Minute))
	write(t, file, "123")
	write(t, filepath.Join(dir, "new"), "")
	if got := w.changes(begin.Add(time.Hour)); !slices.Equal(got, []string{dir}) {
		t.Errorf("after an hour: %q", got)
	}
}

// Windows read the old file, so a second look by Windows must not hide that it changed. What Windows wrote it knows.
func TestOnlyChangesOfTheMachineAreReported(t *testing.T) {
	w := watcher{files: map[string]*watched{}}
	now := time.Now()
	file := filepath.Join(t.TempDir(), "file")
	write(t, file, "1")
	w.use(interop.Read, file, now)
	write(t, file, "12")
	w.use(interop.Read, file, now)
	if got := w.changes(now); !slices.Equal(got, []string{file}) {
		t.Errorf("changed in the machine: %q", got)
	}
	write(t, file, "123")
	w.use(interop.Written, file, now)
	if got := w.changes(now); got != nil {
		t.Errorf("written by Windows: %q", got)
	}
}

// A search through the whole drive lists every folder, and all of them are looked at twice a second.
func TestOnlyTheLastFoldersAreWatched(t *testing.T) {
	w := watcher{files: map[string]*watched{}}
	now := time.Now()
	for i := range maxFolders + 2 {
		w.use(interop.Listed, fmt.Sprint("/no/", i), now.Add(time.Duration(i)))
		w.use(interop.Listed, "/no/0", now.Add(time.Duration(i)))
	}
	if len(w.files) != maxFolders || w.files["/no/0"] == nil || w.files["/no/1"] != nil {
		t.Errorf("%d folders", len(w.files))
	}
}
