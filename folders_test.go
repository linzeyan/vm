package main

import (
	"errors"
	"io/fs"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"golang.org/x/sys/windows"
)

const (
	everyone = "*S-1-1-0"
	guests   = "*S-1-5-32-546"
)

func icacls(t *testing.T, path string, args ...string) {
	t.Helper()
	if out, err := exec.Command("icacls.exe", append([]string{path}, args...)...).CombinedOutput(); err != nil {
		t.Fatalf("%v: %s", err, out)
	}
}

// useLooseFolders puts our folders where every account can change them, like on the second disk of a PC.
func useLooseFolders(t *testing.T) {
	t.Helper()
	useTempHome(t)
	for _, variable := range []string{"XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"} {
		dir := t.TempDir()
		icacls(t, dir, "/grant", everyone+":(OI)(CI)M")
		t.Setenv(variable, dir)
	}
}

// useImage makes this the image of the system called test.
func useImage(t *testing.T, content string) {
	t.Helper()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		answer := content
		if r.URL.Path == "/sums" {
			answer = sumOf([]byte(content)) + "  test.img\n"
		}
		w.Write([]byte(answer))
	}))
	t.Cleanup(server.Close)
	before := systems
	t.Cleanup(func() { systems = before })
	systems = append(slices.Clone(systems), system{name: "test", title: "Test", image: server.URL + "/test.img", sums: server.URL + "/sums"})
}

func permissions(t *testing.T, path string) string {
	t.Helper()
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		t.Fatal(err)
	}
	h, err := windows.CreateFile(name, windows.READ_CONTROL, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE|windows.FILE_SHARE_DELETE, nil,
		windows.OPEN_EXISTING, windows.FILE_FLAG_BACKUP_SEMANTICS|windows.FILE_FLAG_OPEN_REPARSE_POINT, 0)
	if err != nil {
		t.Fatal(path, err)
	}
	defer windows.CloseHandle(h)
	sd, err := windows.GetSecurityInfo(h, windows.SE_FILE_OBJECT, windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		t.Fatal(path, err)
	}
	return sd.String()
}

// onlyForUs fails if somebody besides the user, SYSTEM and Administrators can use the folder or something in it.
func onlyForUs(t *testing.T, dir string) {
	t.Helper()
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		t.Fatal(err)
	}
	entries := func(flags string) string {
		text := "D:"
		for _, who := range []string{user.User.Sid.String(), "SY", "BA"} {
			text += "(A;" + flags + ";FA;;;" + who + ")"
		}
		sd, err := windows.SecurityDescriptorFromString(text)
		if err != nil {
			t.Fatal(err)
		}
		return strings.TrimPrefix(sd.String(), "D:")
	}
	err = filepath.WalkDir(dir, func(path string, e fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		want, got := entries("ID"), permissions(t, path)
		switch {
		case path == dir:
			want = "D:P" + entries("OICI")
		case e.IsDir():
			want = entries("OICIID")
		}
		if !strings.HasSuffix(got, want) || strings.Count(got, "(") != 3 {
			t.Errorf("%s has %s, want %s", path, got, want)
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
}

// Whoever reads the key can log in to the machine, and run Windows programs as the user from there.
func TestFb20261231bNewFolder(t *testing.T) {
	useLooseFolders(t)
	useImage(t, "image")
	this, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	qemu := t.TempDir()
	writeFiles(t, qemu, qemuProgram)
	if err := errors.Join(copyFile(this, filepath.Join(qemu, qemuImgProgram)), choosePath(qemu)); err != nil {
		t.Fatal(err)
	}
	m := &Machine{Name: "dev", System: "test", User: "dev", CPUs: 1, MemoryMB: 512, DiskGB: 5}
	if err := m.create(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(m.path(loginKey)); err != nil {
		t.Fatal(err)
	}
	for _, dir := range []string{configDir(), dataDir(), cacheDir()} {
		onlyForUs(t, dir)
	}
}

// Older versions made the folders with the permissions of the folder above, so others may have been in them already.
func TestFb20261231bOldFolder(t *testing.T) {
	useLooseFolders(t)
	server := newSite(t)
	file, content := needNewQEMU(t, "1")
	server.files["/download/linzeyan/vm/qemu-1/"+file] = content
	m := &Machine{Name: "dev"}
	writeFiles(t, m.path(""), loginKey, "seed/user-data", "serial.log")
	if err := errors.Join(m.save(), os.MkdirAll(configDir(), 0o700), os.WriteFile(settingsPath(), []byte(`{"qemu":"download"}`), 0o600)); err != nil {
		t.Fatal(err)
	}
	icacls(t, m.path(loginKey), "/grant", guests+":F")
	icacls(t, m.path("seed"), "/inheritance:d", "/grant", guests+":(OI)(CI)F")
	writeFiles(t, unpackedQEMU(), qemuImgProgram, "share/bios.bin")
	machine := running(t, filepath.Join(unpackedQEMU(), qemuProgram))
	l, err := net.Listen("unix", m.path(qmpSocket))
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()

	if all, err := machines(); err != nil || len(all) != 1 {
		t.Fatalf("got %v, %v", all, err)
	}
	onlyForUs(t, dataDir())

	t.Run("a machine that runs goes on", func(t *testing.T) {
		if !m.running() {
			t.Error("it looks switched off")
		}
		for _, name := range []string{qemuProgram, qemuImgProgram, "share/bios.bin"} {
			if found, _ := filepath.Glob(filepath.Join(dataDir(), "qemu-*", name)); len(found) != 1 {
				t.Errorf("it runs with a QEMU that has lost its %s", name)
			}
		}
	})
	t.Run("the next one gets a genuine QEMU", func(t *testing.T) {
		qemu, err := needQEMU()
		if err != nil {
			t.Fatal(err)
		}
		if b, _ := os.ReadFile(filepath.Join(qemu, qemuProgram)); string(b) != "1" {
			t.Errorf("%s has %d bytes that others could have written", qemu, len(b))
		}
		onlyForUs(t, dataDir())
	})
	t.Run("only once", func(t *testing.T) {
		server.requests()
		clear(checked)
		if _, err := needQEMU(); err != nil {
			t.Fatal(err)
		}
		if asked := server.requests(); len(asked) != 0 {
			t.Errorf("asked for %v", asked)
		}
		machine.Process.Kill()
		machine.Wait()
		if _, err := needQEMU(); err != nil {
			t.Fatal(err)
		}
		if got, want := names(t, dataDir()), []string{"machines", filepath.Base(unpackedQEMU()), qemuLock}; !slices.Equal(got, want) {
			t.Errorf("got %v, want %v", got, want)
		}
	})
}

// If only the folder itself were looked at, what was not reached before a power cut would stay open for good.
func TestHalfDoneFolderIsFinished(t *testing.T) {
	useLooseFolders(t)
	m := &Machine{Name: "dev"}
	writeFiles(t, m.path(""), loginKey)
	if err := m.save(); err != nil {
		t.Fatal(err)
	}
	foreign := func(path string) {
		icacls(t, path, "/grant", guests+":F")
	}
	foreign(m.path(loginKey))
	writeFiles(t, unpackedQEMU(), qemuProgram, qemuImgProgram)
	letGo, err := lockFile(filepath.Join(unpackedQEMU(), qemuImgProgram), 0) // Windows does not rename the folder now.
	if err != nil {
		t.Fatal(err)
	}
	if _, err := openMachine("dev"); err == nil {
		t.Error("QEMU could not be put away, and nobody says so")
	}
	letGo()
	foreign(m.path(loginKey))
	if _, err := openMachine("dev"); err != nil {
		t.Fatal(err)
	}
	onlyForUs(t, dataDir())
	if missing := lacks(unpackedQEMU()); len(missing) == 0 {
		t.Error("a QEMU that others could replace is still used")
	}
}

// They come from outside our folders or are used to make machines, so new permissions alone do not help.
func TestSettingsAndImagesOfOthersAreNotUsed(t *testing.T) {
	useLooseFolders(t)
	useImage(t, "genuine")
	needNewQEMU(t, "1")
	planted := t.TempDir()
	writeFiles(t, planted, qemuProgram, qemuImgProgram)
	writeFiles(t, cacheDir(), "test.img")
	if err := os.MkdirAll(configDir(), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(settingsPath(), []byte(`{"qemu":"`+filepath.ToSlash(planted)+`","updatesOff":true}`), 0o600); err != nil {
		t.Fatal(err)
	}
	if got, err := findQEMU(); err != nil || got != "" {
		t.Errorf("uses the QEMU in %q, %v", got, err)
	}
	if s, err := loadSettings(); err != nil || !s.UpdatesOff {
		t.Errorf("got %+v, %v", s, err)
	}
	onlyForUs(t, configDir())
	if err := choosePath(planted); err != nil {
		t.Fatal(err)
	}
	clear(checked)
	if got, err := findQEMU(); err != nil || got != planted {
		t.Errorf("the user has said again that it is fine, but got %q, %v", got, err)
	}

	linux, err := findSystem("test")
	if err != nil {
		t.Fatal(err)
	}
	path, err := linux.download()
	if err != nil {
		t.Fatal(err)
	}
	if b, _ := os.ReadFile(path); string(b) != "genuine" {
		t.Errorf("the image is %q", b)
	}
	onlyForUs(t, cacheDir())
}

// Who can change a folder can make it lead to one of their own, and it still belongs to the user.
func TestLinkInAnOldFolderIsRefused(t *testing.T) {
	useLooseFolders(t)
	theirs := t.TempDir()
	writeFiles(t, theirs, "dev/"+loginKey)
	machinesFolder := filepath.Join(dataDir(), "machines")
	if err := os.WriteFile(filepath.Join(theirs, "dev", settingsFile), []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(dataDir(), 0o700); err != nil {
		t.Fatal(err)
	}
	if out, err := exec.Command("cmd.exe", "/c", "mklink", "/J", machinesFolder, theirs).CombinedOutput(); err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	before := permissions(t, filepath.Join(theirs, "dev"))
	for range 2 {
		if _, err := openMachine("dev"); err == nil || !strings.Contains(err.Error(), machinesFolder) || !strings.Contains(err.Error(), theirs) {
			t.Errorf("got %v", err)
		}
	}
	if after := permissions(t, filepath.Join(theirs, "dev")); after != before {
		t.Errorf("a folder that is not ours had %s, and now %s", before, after)
	}
	if err := os.Remove(machinesFolder); err != nil {
		t.Fatal(err)
	}
	writeFiles(t, machinesFolder, "dev/"+loginKey)
	if err := (&Machine{Name: "dev"}).save(); err != nil {
		t.Fatal(err)
	}
	if _, err := openMachine("dev"); err != nil {
		t.Error("it is still refused without the link:", err)
	}
	onlyForUs(t, dataDir())
}

func TestPrivateFolderIsLeftAlone(t *testing.T) {
	useTempHome(t)
	needNewQEMU(t, "1")
	t.Setenv("XDG_DATA_HOME", t.TempDir())
	writeFiles(t, unpackedQEMU(), qemuProgram, qemuImgProgram)
	icacls(t, dataDir(), "/inheritance:d", "/grant", "*S-1-3-0:(OI)(CI)(IO)F")
	before := permissions(t, dataDir())
	if got, err := findQEMU(); err != nil || got != unpackedQEMU() {
		t.Errorf("got %q, %v", got, err)
	}
	if after := permissions(t, dataDir()); after != before {
		t.Errorf("it had %s, and now %s", before, after)
	}
	if got, want := names(t, dataDir()), []string{filepath.Base(unpackedQEMU())}; !slices.Equal(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

// The owner can change the permissions back at any time.
func TestFolderOfAnotherAccountIsRefused(t *testing.T) {
	useLooseFolders(t)
	m := &Machine{Name: "dev"}
	writeFiles(t, m.path(""), loginKey)
	if err := m.save(); err != nil {
		t.Fatal(err)
	}
	if out, err := exec.Command("icacls.exe", dataDir(), "/setowner", guests).CombinedOutput(); err != nil {
		t.Skipf("only an administrator can give a folder away: %s", out)
	}
	before := permissions(t, dataDir())
	refused := func(what string, err error) {
		t.Helper()
		if err == nil {
			t.Errorf("%s: it is used", what)
			return
		}
		for _, w := range []string{dataDir(), "Guests", "owner", "XDG_DATA_HOME"} {
			if !strings.Contains(err.Error(), w) {
				t.Errorf("%s: %v does not say %q", what, err, w)
			}
		}
	}
	for range 2 {
		_, err := openMachine("dev")
		refused("a machine", err)
	}
	_, err := findQEMU()
	refused("QEMU", err)
	_, err = unpackQEMU(func() ([]byte, error) { t.Error("downloads what it cannot use"); return nil, errors.New("") })
	refused("a new QEMU", err)
	if after := permissions(t, dataDir()); after != before {
		t.Errorf("it had %s, and now %s", before, after)
	}
}

func TestFileOfAnotherAccountIsTakenOver(t *testing.T) {
	useLooseFolders(t)
	m := &Machine{Name: "dev"}
	writeFiles(t, m.path(""), loginKey)
	if err := m.save(); err != nil {
		t.Fatal(err)
	}
	if out, err := exec.Command("icacls.exe", m.path(loginKey), "/setowner", guests).CombinedOutput(); err != nil {
		t.Skipf("only an administrator can give a file away: %s", out)
	}
	if _, err := openMachine("dev"); err != nil {
		t.Fatal(err)
	}
	onlyForUs(t, dataDir())
	sd, err := windows.GetNamedSecurityInfo(m.path(loginKey), windows.SE_FILE_OBJECT, windows.OWNER_SECURITY_INFORMATION)
	if err != nil {
		t.Fatal(err)
	}
	if owner, _, err := sd.Owner(); err != nil || owner.IsWellKnown(windows.WinBuiltinGuestsSid) {
		t.Errorf("it still belongs to %v, %v", owner, err)
	}
}
