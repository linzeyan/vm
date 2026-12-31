package main

import (
	"archive/zip"
	"bytes"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

// The test program is vm.exe when a test starts it with these.
const (
	testReleases = "VM_TEST_RELEASES"
	testQEMU     = "VM_TEST_QEMU"
)

func TestMain(m *testing.M) {
	if strings.EqualFold(filepath.Base(os.Args[0]), qemuImgProgram) {
		os.Exit(0)
	}
	if r := os.Getenv(testReleases); r != "" {
		releases, qemuReleases, qemuRelease = r, r, os.Getenv(testQEMU)
		main()
	}
	os.Exit(m.Run())
}

func zipOf(t *testing.T, files map[string]string) []byte {
	t.Helper()
	var b bytes.Buffer
	z := zip.NewWriter(&b)
	for name, content := range files {
		w, err := z.Create(name)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := w.Write([]byte(content)); err != nil {
			t.Fatal(err)
		}
	}
	if err := z.Close(); err != nil {
		t.Fatal(err)
	}
	return b.Bytes()
}

// needNewQEMU makes this the QEMU that the program needs.
func needNewQEMU(t *testing.T, version string) (file string, content []byte) {
	t.Helper()
	content = zipOf(t, map[string]string{qemuProgram: version, qemuImgProgram: version, "share/bios.bin": version})
	file = "qemu-" + version + "-windows-amd64.zip"
	before := qemuRelease
	t.Cleanup(func() { qemuRelease = before })
	qemuRelease = sumOf(content) + "  " + file + "\n"
	return file, content
}

// site is a server with releases. It cuts off the files in cut.
type site struct {
	sync.Mutex
	files map[string][]byte
	cut   map[string]bool
	asked []string
}

func newSite(t *testing.T) *site {
	s := &site{files: map[string][]byte{}, cut: map[string]bool{}}
	server := httptest.NewServer(s)
	t.Cleanup(server.Close)
	before, beforeQEMU := releases, qemuReleases
	t.Cleanup(func() { releases, qemuReleases = before, beforeQEMU })
	releases, qemuReleases = server.URL, server.URL
	return s
}

func (s *site) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	s.Lock()
	defer s.Unlock()
	s.asked = append(s.asked, r.URL.Path)
	content, ok := s.files[r.URL.Path]
	if !ok {
		http.NotFound(w, r)
		return
	}
	w.Header().Set("Content-Length", fmt.Sprint(len(content)))
	if s.cut[r.URL.Path] {
		content = content[:len(content)/2]
	}
	w.Write(content)
}

func (s *site) requests() []string {
	s.Lock()
	defer s.Unlock()
	asked := s.asked
	s.asked = nil
	return asked
}

func beside(t *testing.T, name string) string {
	t.Helper()
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(filepath.Dir(exe), name)
	os.RemoveAll(path)
	t.Cleanup(func() { os.RemoveAll(path) })
	return path
}

func writeFiles(t *testing.T, dir string, files ...string) {
	t.Helper()
	for _, name := range files {
		path := filepath.Join(dir, name)
		if err := errors.Join(os.MkdirAll(filepath.Dir(path), 0o700), os.WriteFile(path, []byte("x"), 0o700)); err != nil {
			t.Fatal(err)
		}
	}
}

func names(t *testing.T, dir string) []string {
	t.Helper()
	files, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	var all []string
	for _, f := range files {
		all = append(all, f.Name())
	}
	return all
}

func failsWith(t *testing.T, err error, code string, words ...string) {
	t.Helper()
	p, _ := errors.AsType[problem](err)
	if err == nil || p.code != code {
		t.Fatalf("got %v with code %q, want code %q", err, p.code, code)
	}
	for _, w := range words {
		if !strings.Contains(err.Error(), w) {
			t.Errorf("%v does not say %q", err, w)
		}
	}
}

func TestQEMUIsLookedForInOrder(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	file, content := needNewQEMU(t, "1")
	expect := func(want string) {
		t.Helper()
		if got, err := findQEMU(); err != nil || got != want {
			t.Fatalf("got %q, %v, want %q", got, err, want)
		}
	}
	expect("")
	_, err := needQEMU()
	failsWith(t, err, "no qemu", "vm qemu download", "vm qemu PATH")

	if err := os.WriteFile(beside(t, file), content, 0o600); err != nil {
		t.Fatal(err)
	}
	expect(unpackedQEMU())
	if got := names(t, filepath.Join(unpackedQEMU(), "share")); !slices.Equal(got, []string{"bios.bin"}) {
		t.Errorf("unpacked %v", got)
	}
	folder := beside(t, "qemu")
	writeFiles(t, folder, qemuProgram)
	expect(unpackedQEMU())
	writeFiles(t, folder, qemuImgProgram)
	expect(folder)

	own := t.TempDir()
	writeFiles(t, own, qemuProgram, qemuImgProgram)
	if err := choosePath(own); err != nil {
		t.Fatal(err)
	}
	expect(own)
	if err := os.Remove(filepath.Join(own, qemuProgram)); err != nil {
		t.Fatal(err)
	}
	expect(folder)
	if asked := server.requests(); len(asked) != 0 {
		t.Errorf("used the network: %v", asked)
	}
}

// Half of a QEMU would be used for good, because the next command finds it.
func TestDamagedQEMUIsRefused(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	file, content := needNewQEMU(t, "1")
	bad := bytes.Clone(content)
	bad[len(bad)/2] ^= 1
	url := "/download/linzeyan/vm/qemu-1/" + file

	refused := func(what string, err error, words ...string) {
		t.Helper()
		failsWith(t, err, "qemu", words...)
		if left := names(t, dataDir()); !slices.Equal(left, []string{qemuLock}) {
			t.Errorf("%s: left behind: %v", what, left)
		}
	}
	refused("no such release", chooseDownload(), "404")
	server.files[url] = bad
	refused("a damaged download", chooseDownload(), "SHA-256")
	server.files[url] = content
	server.cut[url] = true
	refused("a download that was cut off", chooseDownload(), "unexpected EOF")

	path := beside(t, file)
	if err := os.WriteFile(path, bad, 0o600); err != nil {
		t.Fatal(err)
	}
	_, err := findQEMU()
	refused("a damaged file next to vm.exe", err, path, "SHA-256")

	server.cut[url] = false
	if err := chooseDownload(); err != nil {
		t.Fatal("the damaged file next to vm.exe is in the way of a good one:", err)
	}
	if got, err := findQEMU(); err != nil || got != unpackedQEMU() {
		t.Errorf("got %q, %v", got, err)
	}
}

func TestDownloadIsRemembered(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	file, content := needNewQEMU(t, "1")
	server.files["/download/linzeyan/vm/qemu-1/"+file] = content
	for range 2 {
		if err := chooseDownload(); err != nil {
			t.Fatal(err)
		}
	}
	if asked := server.requests(); len(asked) != 1 {
		t.Errorf("asked for %v", asked)
	}
	first := unpackedQEMU()

	file, content = needNewQEMU(t, "2")
	server.files["/download/linzeyan/vm/qemu-2/"+file] = content
	if got, err := needQEMU(); err != nil || got != unpackedQEMU() || got == first {
		t.Fatalf("a new vm.exe does not get its QEMU: %q, %v", got, err)
	}
	if _, err := os.Stat(first); err == nil {
		t.Error("the old one is still there")
	}
}

func TestTwoCommandsUnpackQEMUOnce(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	file, content := needNewQEMU(t, "1")
	server.files["/download/linzeyan/vm/qemu-1/"+file] = content
	var all sync.WaitGroup
	for range 4 {
		all.Go(func() {
			if err := chooseDownload(); err != nil {
				t.Error(err)
			}
		})
	}
	all.Wait()
	if asked := server.requests(); len(asked) != 1 {
		t.Errorf("asked for %v", asked)
	}
	if missing := lacks(unpackedQEMU()); len(missing) != 0 {
		t.Errorf("no %v", missing)
	}
}

// running starts a program with this path that goes on for a minute.
func running(t *testing.T, path string) *exec.Cmd {
	t.Helper()
	if err := copyFile(`C:\Windows\System32\PING.EXE`, path); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(path, "-n", "60", "127.0.0.1")
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { cmd.Process.Kill(); cmd.Wait() })
	time.Sleep(300 * time.Millisecond)
	return cmd
}

// Windows lets others rename the folder of a program that runs and delete most of it, and the machine breaks later.
func TestQEMUInUseIsNotRemoved(t *testing.T) {
	useTempHome(t)
	needNewQEMU(t, "1")
	old, chosen := filepath.Join(dataDir(), "qemu-ef16ec25"), filepath.Join(dataDir(), "qemu-0c05e000")
	half, notOurs := filepath.Join(dataDir(), "qemu-00000000.part"), filepath.Join(dataDir(), "qemu-mine")
	writeFiles(t, old, qemuImgProgram, "a.dll", "share/bios.bin")
	writeFiles(t, chosen, qemuProgram, qemuImgProgram)
	writeFiles(t, half, "share/bios.bin")
	writeFiles(t, notOurs, qemuProgram)
	writeFiles(t, unpackedQEMU(), qemuProgram, qemuImgProgram)
	machine := running(t, filepath.Join(old, qemuProgram))

	removeOldQEMU(chosen)
	if got := names(t, old); !slices.Equal(got, []string{"a.dll", qemuImgProgram, qemuProgram, "share"}) {
		t.Fatalf("a machine is running with it, and there is only %v", got)
	}
	if _, err := os.Stat(half); err == nil {
		t.Error("what was not unpacked completely is still there")
	}
	machine.Process.Kill()
	machine.Wait()
	removeOldQEMU(chosen)
	want := []string{filepath.Base(unpackedQEMU()), filepath.Base(chosen), filepath.Base(notOurs), qemuLock}
	slices.Sort(want)
	if got := names(t, dataDir()); !slices.Equal(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestPathsForQEMU(t *testing.T) {
	useTempHome(t)
	_, content := needNewQEMU(t, "1")
	dir := t.TempDir()
	writeFiles(t, dir, "half/"+qemuProgram, "whole/"+qemuProgram, "whole/"+qemuImgProgram)
	at := func(name string) string { return filepath.Join(dir, name) }
	failsWith(t, choosePath(at("nothere")), "qemu", "nothere")
	failsWith(t, choosePath(at("half")), "qemu", "no "+qemuImgProgram)
	failsWith(t, choosePath(dir), "qemu", "no "+qemuProgram, "no "+qemuImgProgram)
	if err := errors.Join(os.WriteFile(at("other.zip"), zipOf(t, map[string]string{"a": "b"}), 0o600), os.WriteFile(at("ours (1).zip"), content, 0o600)); err != nil {
		t.Fatal(err)
	}
	failsWith(t, choosePath(at("other.zip")), "qemu", "other.zip", "qemu-1-windows-amd64.zip")
	if s, err := loadSettings(); err != nil || s != (settings{}) {
		t.Errorf("a path that was refused is remembered: %+v, %v", s, err)
	}

	for path, want := range map[string]string{
		at("whole"):                 at("whole"),
		at("whole/" + qemuProgram):  at("whole"),
		at("whole") + `\..\whole\.`: at("whole"),
		at("ours (1).zip"):          unpackedQEMU(),
	} {
		if err := choosePath(path); err != nil {
			t.Fatal(err)
		}
		if got, err := findQEMU(); err != nil || got != want {
			t.Errorf("%s: got %q, %v", path, got, err)
		}
	}
}
