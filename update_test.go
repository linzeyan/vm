package main

import (
	"bytes"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

// publish makes this the newest release.
func (s *site) publish(t *testing.T, version, program string) (url string) {
	url = "/download/v" + version + "/vm-" + version + "-windows-amd64.zip"
	s.Lock()
	defer s.Unlock()
	window := "window of " + program
	s.files["/latest/download/latest.txt"] = []byte(version + "\n" + sumOf([]byte(program)) + "  vm.exe\n" + sumOf([]byte(window)) + "  vm-gui.exe\n")
	s.files[url] = zipOf(t, map[string]string{"vm.exe": program, "vm-gui.exe": window, "LICENSE": "GPL"})
	return url
}

func TestUpdateReplacesAProgramThatRuns(t *testing.T) {
	server := newSite(t)
	url := server.publish(t, "0.10.0", "new")
	dir := t.TempDir()
	exe := filepath.Join(dir, "vm.exe")
	machine := running(t, exe)

	if got, err := install(exe, "0.9.0"); err != nil || got != "0.10.0" {
		t.Fatalf("got %q, %v", got, err)
	}
	if b, _ := os.ReadFile(exe); string(b) != "new" {
		t.Errorf("vm.exe is %q", b)
	}
	if asked := server.requests(); !slices.Equal(asked, []string{"/latest/download/latest.txt", url}) {
		t.Errorf("asked for %v", asked)
	}
	writeFiles(t, dir, "vm.exe.1.new", "vm.exe.mine.old", "my vm.exe.1.old")
	removeReplaced(exe)
	if got := names(t, dir); len(got) != 4 {
		t.Errorf("the program that runs should still be there, and what the user made: %v", got)
	}
	machine.Process.Kill()
	machine.Wait()
	removeReplaced(exe)
	if got := names(t, dir); !slices.Equal(got, []string{"my vm.exe.1.old", "vm.exe", "vm.exe.mine.old"}) {
		t.Errorf("got %v", got)
	}
}

// A process that is still running after an update knows only its own version, so the one of the file counts.
func TestOnlyNewerVersionsAreInstalled(t *testing.T) {
	server := newSite(t)
	exe := filepath.Join(t.TempDir(), "vm.exe")
	if err := os.WriteFile(exe, []byte("old"), 0o700); err != nil {
		t.Fatal(err)
	}
	for _, c := range []struct{ newest, installed string }{
		{"0.1.0", "0.1.0"}, {"0.2.0", "0.3.0"}, {"0.9.0", "0.10.0"}, {"0.9.9", "1.0.0"},
	} {
		server.publish(t, c.newest, "new")
		if got, err := install(exe, c.installed); err != nil || got != "" {
			t.Errorf("%s replaces %s: %q, %v", c.newest, c.installed, got, err)
		}
		if asked := server.requests(); len(asked) != 1 {
			t.Errorf("asked for %v", asked)
		}
	}
	if got, err := install(exe, ""); err != nil || got != "0.9.9" {
		t.Errorf("a program without a version is not replaced: %q, %v", got, err)
	}
	if got, err := versionOf(`C:\Windows\System32\where.exe`); err != nil || got != "" {
		t.Errorf("a program that does not know its version: %q, %v", got, err)
	}
	if _, err := versionOf(filepath.Join(t.TempDir(), "vm.exe")); err == nil {
		t.Error("a file that is not there has a version")
	}
}

func TestFailedUpdateChangesNothing(t *testing.T) {
	server := newSite(t)
	dir := t.TempDir()
	exe := filepath.Join(dir, "vm.exe")
	if err := os.WriteFile(exe, []byte("old"), 0o700); err != nil {
		t.Fatal(err)
	}
	fails := func(what, why string) {
		t.Helper()
		if got, err := install(exe, "0.1.0"); err == nil || !strings.Contains(err.Error(), why) {
			t.Errorf("%s: got %q, %v", what, got, err)
		}
		if b, _ := os.ReadFile(exe); string(b) != "old" || len(names(t, dir)) != 1 {
			t.Errorf("%s: vm.exe is %q, the folder has %v", what, b, names(t, dir))
		}
	}
	fails("no release", "404")
	const list = "/latest/download/latest.txt"
	for _, text := range []string{"", "<html>\nx  vm.exe\n", "0.2.0\n", "0.2.0\nx  other.exe\n", "../0.2.0\nx  vm.exe\n"} {
		server.files[list] = []byte(text)
		fails(text, "not complete")
	}
	url := server.publish(t, "0.2.0", "new")
	good := server.files[url]
	delete(server.files, url)
	fails("a release without the file", "404")
	server.files[url] = zipOf(t, map[string]string{"vm.exe": "neW"})
	fails("another program", "SHA-256")
	server.files[url] = zipOf(t, map[string]string{"a.exe": "new"})
	fails("no program", "damaged")
	server.files[url] = []byte("<html>")
	fails("no zip", "damaged")
	server.files[url], server.cut[url] = good, true
	fails("a download that was cut off", "unexpected EOF")
	server.cut[url] = false

	server.requests()
	icacls(t, dir, "/deny", everyone+":(WD)")
	fails("a folder we cannot write to", "denied")
	icacls(t, dir, "/remove:d", everyone)
	if asked := server.requests(); !slices.Equal(asked, []string{list}) {
		t.Errorf("downloads what it cannot write: %v", asked)
	}
	releases = "http://127.0.0.1:1"
	fails("no network", "refused")
}

// A new window with an old vm.exe cannot work, but it is only like that until the next try, which an old vm.exe makes.
func TestTheWindowIsReplacedWithTheProgram(t *testing.T) {
	server := newSite(t)
	url := server.publish(t, "0.2.0", "new")
	dir := t.TempDir()
	exe, window := filepath.Join(dir, "vm.exe"), filepath.Join(dir, windowProgram)
	for _, path := range []string{exe, window} {
		if err := os.WriteFile(path, []byte("old"), 0o700); err != nil {
			t.Fatal(err)
		}
	}
	is := func(what, wantProgram, wantWindow string) {
		t.Helper()
		program, _ := os.ReadFile(exe)
		content, _ := os.ReadFile(window)
		if string(program) != wantProgram || string(content) != wantWindow || len(names(t, dir)) != 2 {
			t.Errorf("%s: vm.exe is %q, its window %q, the folder has %v", what, program, content, names(t, dir))
		}
	}
	good := server.files[url]
	server.files[url] = zipOf(t, map[string]string{"vm.exe": "new", windowProgram: "another"})
	if _, err := install(exe, "0.1.0"); err == nil || !strings.Contains(err.Error(), "SHA-256 of "+windowProgram) {
		t.Error(err)
	}
	is("a damaged window", "old", "old")

	server.files[url] = good
	release, err := lockFile(window, 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := install(exe, "0.1.0"); err == nil {
		t.Error("it replaced a file that another program holds")
	}
	release()
	is("a window that cannot be replaced", "old", "old")

	if _, err := install(exe, "0.1.0"); err != nil {
		t.Error(err)
	}
	for _, path := range []string{exe, window} {
		removeReplaced(path)
	}
	is("an update", "new", "window of new")
}

// vmProgram is a vm.exe in a folder of its own. It uses the releases and the QEMU of this test.
func vmProgram(t *testing.T) string {
	t.Helper()
	this, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	dir, err := os.MkdirTemp("", "vm-program")
	if err != nil {
		t.Fatal(err)
	}
	// Windows may still hold a program that has just ended.
	t.Cleanup(func() { retry(func() error { return os.RemoveAll(dir) }) })
	exe := filepath.Join(dir, "vm.exe")
	if err := copyFile(this, exe); err != nil {
		t.Fatal(err)
	}
	t.Setenv(testReleases, releases)
	t.Setenv(testQEMU, qemuRelease)
	return exe
}

func TestProgramsUpdateThemselvesOneAtATime(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	url := server.publish(t, "9.0.0", "new")
	exe := vmProgram(t)
	var first, second bytes.Buffer
	update := func(out *bytes.Buffer) *exec.Cmd {
		cmd := exec.Command(exe, "update")
		cmd.Stderr = out
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		return cmd
	}
	server.Lock()
	one := update(&first)
	time.Sleep(time.Second)
	two := update(&second)
	err := two.Wait()
	server.Unlock()
	if err == nil || !strings.Contains(second.String(), "another vm is updating") {
		t.Errorf("the second one: %v, %s", err, second.String())
	}
	if err := one.Wait(); err != nil || !strings.Contains(first.String(), "vm 9.0.0 is installed") {
		t.Errorf("the first one: %v, %s", err, first.String())
	}
	if b, _ := os.ReadFile(exe); string(b) != "new" {
		t.Errorf("vm.exe has %d bytes", len(b))
	}
	if asked := server.requests(); !slices.Equal(asked, []string{"/latest/download/latest.txt", url}) {
		t.Errorf("asked for %v", asked)
	}
}

func TestUpdatesCanBeOff(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	server.publish(t, version, "new")
	if err := errors.Join(changeSettings(func(s *settings) { s.QEMU = downloadQEMU }), updateCommand([]string{"off"})); err != nil {
		t.Fatal(err)
	}
	if _, err := updateUnlessOff(); err != nil {
		t.Fatal(err)
	}
	if asked := server.requests(); len(asked) != 0 {
		t.Errorf("updates are off, but it asked for %v", asked)
	}
	if err := updateCommand([]string{"on"}); err != nil {
		t.Fatal(err)
	}
	t.Setenv(testReleases, releases)
	if installed, err := updateUnlessOff(); err != nil || installed != "" {
		t.Errorf("got %q, %v", installed, err)
	}
	if asked := server.requests(); len(asked) != 1 {
		t.Errorf("updates are on, but it asked for %v", asked)
	}
	if s, err := loadSettings(); err != nil || s.QEMU != downloadQEMU {
		t.Errorf("the other settings are gone: %+v, %v", s, err)
	}
	if err := updateCommand([]string{"maybe"}); !errors.Is(err, errUsage) {
		t.Error(err)
	}
}

// A window that is closed takes its end of the pipe along, but what it asked for goes on.
func TestItGoesOnWithoutTheProgramThatAsked(t *testing.T) {
	useTempHome(t)
	server := newSite(t)
	server.publish(t, "9.0.0", "new")
	exe := vmProgram(t)
	cmd := exec.Command(exe, "--json", "update")
	notices, err := cmd.StderrPipe()
	if err != nil {
		t.Fatal(err)
	}
	server.Lock()
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	notices.Close()
	server.Unlock()
	if err := cmd.Wait(); err != nil {
		t.Error(err)
	}
	if b, _ := os.ReadFile(exe); string(b) != "new" {
		t.Errorf("vm.exe has %d bytes", len(b))
	}
}
