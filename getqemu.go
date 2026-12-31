package main

import (
	"archive/zip"
	"bytes"
	"crypto/sha256"
	_ "embed"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"golang.org/x/term"
)

// Where the files of our releases are. The Makefile can change it, to try them without GitHub.
var (
	releases     = "https://github.com/linzeyan/vm/releases"
	qemuReleases = "https://github.com/linzeyan/qemu-msys2/releases"
)

// qemuRelease has the SHA-256 and the name of the file with the QEMU that this program needs.
//
//go:embed qemu.sha256
var qemuRelease string

const (
	qemuProgram    = "qemu-system-x86_64.exe"
	qemuImgProgram = "qemu-img.exe"
	downloadQEMU   = "download"
)

func neededQEMU() (sum, file string) {
	sum, file, _ = strings.Cut(strings.TrimSpace(qemuRelease), "  ")
	return sum, file
}

// unpackedQEMU is the folder where the QEMU that this program needs belongs.
func unpackedQEMU() string {
	sum, _ := neededQEMU()
	return filepath.Join(dataDir(), "qemu-"+sum[:8])
}

// lacks returns the programs that a folder with QEMU should have but this one has not.
func lacks(dir string) []string {
	var missing []string
	for _, name := range []string{qemuProgram, qemuImgProgram} {
		if info, err := os.Stat(filepath.Join(dir, name)); err != nil || info.IsDir() {
			missing = append(missing, name)
		}
	}
	return missing
}

// findQEMU returns the folder with the QEMU to use, or "" if this computer has none that we know of.
func findQEMU() (string, error) {
	s, err := loadSettings()
	if err != nil {
		return "", err
	}
	if err := private(dataDir(), false); err != nil {
		return "", err
	}
	exe, err := os.Executable()
	if err != nil {
		return "", err
	}
	for _, dir := range []string{s.QEMU, filepath.Join(filepath.Dir(exe), "qemu"), unpackedQEMU()} {
		if filepath.IsAbs(dir) && len(lacks(dir)) == 0 {
			return dir, nil
		}
	}
	_, file := neededQEMU()
	beside := filepath.Join(filepath.Dir(exe), file)
	if _, err := os.Stat(beside); errors.Is(err, fs.ErrNotExist) {
		return "", nil
	}
	return unpackQEMU(func() ([]byte, error) { return readQEMU(beside) })
}

// needQEMU returns the folder with QEMU, and gets it first if there is none.
func needQEMU() (string, error) {
	dir, err := findQEMU()
	if err != nil {
		return "", err
	}
	if dir == "" {
		if err := getQEMU(); err != nil {
			return "", err
		}
		if dir, err = findQEMU(); err != nil {
			return "", err
		}
	}
	removeOldQEMU(dir)
	return dir, nil
}

const howToGetQEMU = "QEMU is needed and not here yet. Download it with: vm qemu download, or say where it is: vm qemu PATH"

// getQEMU does what the user chose before, or else asks, but only if someone is there to answer.
func getQEMU() error {
	s, err := loadSettings()
	if err != nil {
		return err
	}
	if s.QEMU == downloadQEMU {
		return chooseDownload()
	}
	if asJSON || !term.IsTerminal(int(os.Stdin.Fd())) {
		return problemf("no qemu", howToGetQEMU)
	}
	for {
		answer, err := askForQEMU()
		if err != nil {
			return fmt.Errorf("%s (%w)", howToGetQEMU, err)
		}
		switch answer {
		case answerDownload:
			return chooseDownload()
		case answerPath:
			if path := pickQEMU(); path != "" {
				return choosePath(path)
			}
		default:
			return problemf("no qemu", howToGetQEMU)
		}
	}
}

func chooseDownload() error {
	_, err := unpackQEMU(func() ([]byte, error) {
		sum, file := neededQEMU()
		b, err := fetch("qemu", "QEMU", qemuReleases+"/download/linzeyan/vm/"+strings.TrimSuffix(file, "-windows-amd64.zip")+"/"+file)
		if err != nil {
			return nil, problemf("qemu", "%w", err)
		}
		if sumOf(b) != sum {
			return nil, problemf("qemu", "the download of %s is damaged\nits SHA-256 is %s, not %s", file, sumOf(b), sum)
		}
		return b, nil
	})
	if err != nil {
		return err
	}
	return changeSettings(func(s *settings) { s.QEMU = downloadQEMU })
}

// choosePath takes a folder with QEMU, a program in it, or the file from our releases.
func choosePath(path string) error {
	path, err := filepath.Abs(path)
	if err != nil {
		return err
	}
	info, err := os.Stat(path)
	if err != nil {
		return problemf("qemu", "%w", err)
	}
	if !info.IsDir() && strings.EqualFold(filepath.Base(path), qemuProgram) {
		path = filepath.Dir(path)
	} else if !info.IsDir() {
		b, err := readQEMU(path)
		if err != nil {
			return err
		}
		if _, err := unpackQEMU(func() ([]byte, error) { return b, nil }); err != nil {
			return err
		}
		return changeSettings(func(s *settings) { s.QEMU = "" })
	}
	if missing := lacks(path); len(missing) > 0 {
		return problemf("qemu", "%s is not a folder with QEMU, it has no %s", path, strings.Join(missing, " and no "))
	}
	return changeSettings(func(s *settings) { s.QEMU = path })
}

// readQEMU reads the file from our releases.
func readQEMU(path string) ([]byte, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, problemf("qemu", "%w", err)
	}
	defer f.Close()
	const moreThanItHas = 256 << 20
	b, err := io.ReadAll(io.LimitReader(f, moreThanItHas))
	if err != nil {
		return nil, problemf("qemu", "%w", err)
	}
	if sum, file := neededQEMU(); sumOf(b) != sum {
		return nil, problemf("qemu", "%s is damaged, or it is not %s\nits SHA-256 is not %s", path, file, sum)
	}
	return b, nil
}

func sumOf(b []byte) string {
	sum := sha256.Sum256(b)
	return hex.EncodeToString(sum[:])
}

// unpackQEMU unpacks what read returns, unless another vm command has done that while we waited for it.
func unpackQEMU(read func() ([]byte, error)) (string, error) {
	if err := private(dataDir(), true); err != nil {
		return "", err
	}
	unlock, err := lockFile(filepath.Join(dataDir(), qemuLock), 30*time.Minute)
	if err != nil {
		return "", err
	}
	defer unlock()
	dir := unpackedQEMU()
	if len(lacks(dir)) == 0 {
		return dir, nil
	}
	b, err := read()
	if err != nil {
		return "", err
	}
	z, err := zip.NewReader(bytes.NewReader(b), int64(len(b)))
	if err != nil {
		return "", err
	}
	part := dir + ".part"
	if err := errors.Join(os.RemoveAll(part), os.RemoveAll(dir)); err != nil {
		return "", err
	}
	if err := os.CopyFS(part, z); err != nil {
		return "", fmt.Errorf("unpacking QEMU: %w", err)
	}
	return dir, retry(func() error { return os.Rename(part, dir) })
}

const qemuLock = "qemu.lock"

var ownQEMU = regexp.MustCompile(`^qemu-[0-9a-f]{8}(\.part|\.[0-9]+\.old)?$`)

// removeOldQEMU removes what other versions of this program unpacked and what was put away, except what a machine is running with.
func removeOldQEMU(used string) {
	unlock, err := lockFile(filepath.Join(dataDir(), qemuLock), 0)
	if err != nil {
		return
	}
	defer unlock()
	all, _ := filepath.Glob(filepath.Join(dataDir(), "qemu-*"))
	for _, dir := range all {
		if !ownQEMU.MatchString(filepath.Base(dir)) || strings.EqualFold(dir, used) || strings.EqualFold(dir, unpackedQEMU()) {
			continue
		}
		err := os.Remove(filepath.Join(dir, qemuProgram))
		if err == nil || errors.Is(err, fs.ErrNotExist) {
			os.RemoveAll(dir)
		}
	}
}

// showQEMU is the command "vm qemu".
func showQEMU(args []string) error {
	switch {
	case len(args) > 1:
		return errUsage
	case len(args) == 1 && args[0] == downloadQEMU:
		if err := chooseDownload(); err != nil {
			return err
		}
	case len(args) == 1:
		if err := choosePath(args[0]); err != nil {
			return err
		}
	}
	dir, err := findQEMU()
	switch {
	case err != nil:
		return err
	case asJSON:
		return printJSON(struct {
			Path string `json:"path"`
		}{dir})
	case dir == "":
		fmt.Println(howToGetQEMU)
	default:
		fmt.Println(dir)
	}
	return nil
}
