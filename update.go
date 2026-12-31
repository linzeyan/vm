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
	newest, sum, err := newestRelease()
	if err != nil || slices.Compare(versionNumbers(newest), versionNumbers(installed)) <= 0 {
		return "", err
	}
	f, err := os.CreateTemp(filepath.Dir(exe), filepath.Base(exe)+".*.new")
	if err != nil {
		return "", err
	}
	part := f.Name()
	f.Close()
	defer os.Remove(part)

	b, err := fetch("vm", "vm "+newest, fmt.Sprintf("%s/download/v%s/vm-%s-windows-amd64.zip", releases, newest, newest))
	if err != nil {
		return "", err
	}
	z, err := zip.NewReader(bytes.NewReader(b), int64(len(b)))
	if err != nil {
		return "", fmt.Errorf("the download of vm %s is damaged: %w", newest, err)
	}
	program, err := fs.ReadFile(z, "vm.exe")
	if err != nil {
		return "", fmt.Errorf("the download of vm %s is damaged: %w", newest, err)
	}
	if got := sumOf(program); got != sum {
		return "", fmt.Errorf("the download of vm %s is damaged: its SHA-256 is %s, not %s", newest, got, sum)
	}
	if err := writeToDisk(part, program); err != nil {
		return "", err
	}

	old := strings.TrimSuffix(part, ".new") + ".old"
	if err := retry(func() error { return os.Rename(exe, old) }); err != nil {
		return "", err
	}
	if err := retry(func() error { return os.Rename(part, exe) }); err != nil {
		return "", errors.Join(err, os.Rename(old, exe))
	}
	return newest, nil
}

// newestRelease returns the version of the newest release and the SHA-256 of its vm.exe.
func newestRelease() (newest, sum string, err error) {
	r, err := get(onlyHTTPS, releases+"/latest/download/latest.txt")
	if err != nil {
		return "", "", err
	}
	defer r.Body.Close()
	b, err := io.ReadAll(r.Body)
	if err != nil {
		return "", "", err
	}
	lines := strings.Split(strings.ReplaceAll(string(b), "\r\n", "\n"), "\n")
	for _, line := range lines[1:] {
		if sum, ok := strings.CutSuffix(line, "  vm.exe"); ok && versionNumbers(lines[0]) != nil {
			return lines[0], sum, nil
		}
	}
	return "", "", errors.New("the latest.txt of the newest release is not complete")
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
