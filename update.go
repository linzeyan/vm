package main

import (
	"archive/zip"
	"bytes"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"golang.org/x/sys/windows"
)

// keepUpdated looks for a newer version soon after the start, and then every day.
func keepUpdated() {
	for wait := time.Minute; ; wait = 24 * time.Hour {
		time.Sleep(wait)
		if installed, err := updateUnlessOff(); err != nil {
			logEnd("updating", err)
		} else if installed != "" {
			fmt.Fprintf(os.Stderr, "%s updated to %s\n", time.Now().Format(time.DateTime), installed)
		}
	}
}

func updateUnlessOff() (string, error) {
	s, err := loadSettings()
	if err != nil {
		return "", err
	}
	return update(!s.UpdatesOff)
}

// update removes what earlier updates left. If look is on, it then replaces the file of this program when there is a
// newer release, and returns that version. What is running goes on as it is.
func update(look bool) (string, error) {
	exe, err := os.Executable()
	if err != nil {
		return "", err
	}
	if err := private(cacheDir(), true); err != nil {
		return "", err
	}
	unlock, err := lockFile(filepath.Join(cacheDir(), "update.lock"), 0)
	if errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		return "", errors.New("another vm is updating at the moment")
	}
	if err != nil {
		return "", err
	}
	defer unlock()
	removeReplaced(exe)
	removeReplaced(filepath.Join(filepath.Dir(exe), windowProgram))
	if !look {
		return "", nil
	}
	installed, err := versionOf(exe)
	if err != nil {
		return "", err
	}
	return install(exe, installed)
}

// versionOf asks the file, which may be newer than this process. It returns "" if the program is too old to know.
func versionOf(exe string) (string, error) {
	out, err := exec.Command(exe, "version").Output()
	if _, ok := errors.AsType[*exec.ExitError](err); ok {
		return "", nil
	}
	return strings.TrimSpace(string(out)), err
}

func install(exe, installed string) (string, error) {
	newest, sums, err := newestRelease()
	if err != nil || slices.Compare(versionNumbers(newest), versionNumbers(installed)) <= 0 {
		return "", err
	}
	// The window goes first. If that fails, this program stays old, and the next time both are tried again.
	files := []newFile{{exe, "vm.exe"}}
	if window := windowOf(exe); window != "" && sums[windowProgram] != "" {
		files = []newFile{{window, windowProgram}, files[0]}
	}
	if err := canCreateIn(filepath.Dir(exe)); err != nil {
		return "", err
	}
	b, err := fetch("vm", "vm "+newest, fmt.Sprintf("%s/download/v%s/vm-%s-windows-amd64.zip", releases, newest, newest))
	if err != nil {
		return "", err
	}
	z, err := zip.NewReader(bytes.NewReader(b), int64(len(b)))
	if err != nil {
		return "", fmt.Errorf("the download of vm %s is damaged: %w", newest, err)
	}
	contents := make([][]byte, len(files))
	for i, f := range files {
		if contents[i], err = fs.ReadFile(z, f.name); err != nil {
			return "", fmt.Errorf("the download of vm %s is damaged: %w", newest, err)
		}
		if got := sumOf(contents[i]); got != sums[f.name] {
			return "", fmt.Errorf("the download of vm %s is damaged: the SHA-256 of %s is %s, not %s", newest, f.name, got, sums[f.name])
		}
	}
	for i, f := range files {
		if err := replace(f.path, contents[i]); err != nil {
			return "", err
		}
	}
	return newest, nil
}

// newFile is a file on this computer, and what it is called in a release.
type newFile struct{ path, name string }

const windowProgram = "vm-gui.exe"

// windowOf returns the program with the window if it is next to this one, or "".
func windowOf(exe string) string {
	path := filepath.Join(filepath.Dir(exe), windowProgram)
	if _, err := os.Stat(path); err != nil {
		return ""
	}
	return path
}

func canCreateIn(dir string) error {
	f, err := os.CreateTemp(dir, "vm.exe.*.new")
	if err != nil {
		return err
	}
	return errors.Join(f.Close(), os.Remove(f.Name()))
}

// replace gives a program new content, also while it runs.
func replace(exe string, content []byte) error {
	f, err := os.CreateTemp(filepath.Dir(exe), filepath.Base(exe)+".*.new")
	if err != nil {
		return err
	}
	part := f.Name()
	f.Close()
	defer os.Remove(part)
	if err := writeToDisk(part, content); err != nil {
		return err
	}
	old := strings.TrimSuffix(part, ".new") + ".old"
	if err := retry(func() error { return os.Rename(exe, old) }); err != nil {
		return err
	}
	if err := retry(func() error { return os.Rename(part, exe) }); err != nil {
		return errors.Join(err, os.Rename(old, exe))
	}
	return nil
}

// newestRelease returns the version of the newest release and the SHA-256 of each program in it.
func newestRelease() (newest string, sums map[string]string, err error) {
	r, err := get(onlyHTTPS, releases+"/latest/download/latest.txt")
	if err != nil {
		return "", nil, err
	}
	defer r.Body.Close()
	b, err := io.ReadAll(r.Body)
	if err != nil {
		return "", nil, err
	}
	lines := strings.Split(strings.ReplaceAll(string(b), "\r\n", "\n"), "\n")
	sums = map[string]string{}
	for _, line := range lines[1:] {
		if sum, name, ok := strings.Cut(line, "  "); ok {
			sums[name] = sum
		}
	}
	if versionNumbers(lines[0]) == nil || sums["vm.exe"] == "" {
		return "", nil, errors.New("the latest.txt of the newest release is not complete")
	}
	return lines[0], sums, nil
}

// versionNumbers returns nil, which is before all versions, if text is not one.
func versionNumbers(text string) []uint64 {
	var numbers []uint64
	for part := range strings.SplitSeq(text, ".") {
		n, err := strconv.ParseUint(part, 10, 32)
		if err != nil {
			return nil
		}
		numbers = append(numbers, n)
	}
	return numbers
}

func removeReplaced(exe string) {
	left := regexp.MustCompile(`(?i)^` + regexp.QuoteMeta(filepath.Base(exe)) + `\.[0-9]+\.(old|new)$`)
	files, _ := os.ReadDir(filepath.Dir(exe))
	for _, f := range files {
		if left.MatchString(f.Name()) {
			os.Remove(filepath.Join(filepath.Dir(exe), f.Name()))
		}
	}
}

// updateCommand is the command "vm update".
func updateCommand(args []string) error {
	switch {
	case len(args) == 0:
		installed, err := update(true)
		if err != nil {
			return err
		}
		if installed == "" {
			tell("done", "vm %s is the newest version", version)
		} else {
			tell("done", "vm %s is installed, the next command uses it", installed)
		}
		return nil
	case len(args) == 1 && (args[0] == "on" || args[0] == "off"):
		return changeSettings(func(s *settings) { s.UpdatesOff = args[0] == "off" })
	}
	return errUsage
}
