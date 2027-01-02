package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"maps"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"sync/atomic"
	"syscall"
	"testing"
	"time"
	"unicode/utf16"
	"unsafe"

	"github.com/pkg/sftp"
	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"
)

func useTempHome(t *testing.T) {
	t.Helper()
	home := t.TempDir()
	t.Cleanup(func() { retry(func() error { return os.RemoveAll(home) }) })
	t.Setenv("USERPROFILE", home)
	t.Setenv("XDG_CONFIG_HOME", "")
	data, err := os.MkdirTemp("", "vm") // A socket cannot have a long path, and t.TempDir has the name of the test in it.
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := retry(func() error { return os.RemoveAll(data) }); err != nil {
			t.Error(err)
		}
	})
	t.Setenv("XDG_DATA_HOME", data)
	t.Setenv("XDG_CACHE_HOME", "")
	if err := private(dataDir(), true); err != nil {
		t.Fatal(err)
	}
}

func nothingIsKept(t *testing.T) {
	t.Helper()
	for _, dir := range []string{configDir(), dataDir(), cacheDir()} {
		if files, _ := os.ReadDir(dir); len(files) != 0 {
			t.Errorf("there is %v in %s", files, dir)
		}
	}
}

func TestFoldersFollowXDG(t *testing.T) {
	useTempHome(t)
	user := os.Getenv("USERPROFILE")
	for _, c := range []struct {
		variable, usual string
		dir             func() string
	}{
		{"XDG_CONFIG_HOME", `.config\vm`, configDir},
		{"XDG_DATA_HOME", `.local\share\vm`, dataDir},
		{"XDG_CACHE_HOME", `.cache\vm`, cacheDir},
	} {
		for value, want := range map[string]string{
			"":        filepath.Join(user, c.usual),
			"here":    filepath.Join(user, c.usual),
			`D:\mine`: `D:\mine\vm`,
		} {
			t.Setenv(c.variable, value)
			if got := c.dir(); got != want {
				t.Errorf("%s=%s: got %s, want %s", c.variable, value, got, want)
			}
		}
	}
}

// A name becomes a folder that rm deletes, a host name and a QEMU argument.
func TestMachineNames(t *testing.T) {
	for _, name := range []string{"dev", "a", "work-2", strings.Repeat("a", 32)} {
		if err := checkName(name); err != nil {
			t.Error(err)
		}
	}
	for _, name := range []string{"", ".", "..", "-dev", "dev-", "Dev", "a b", `a\b`, "a/b", "a,b", "con", "com1", strings.Repeat("a", 33)} {
		if checkName(name) == nil {
			t.Errorf("%q was accepted", name)
		}
	}
}

// With a longer path QEMU runs, but every command thinks that the machine is off.
func TestFolderIsShortEnoughForASocket(t *testing.T) {
	m := &Machine{Name: "dev"}
	for more, ok := range map[int]bool{0: true, 1: false} {
		const rest = len(`C:\` + `\vm\machines\dev\` + qmpSocket)
		t.Setenv("XDG_DATA_HOME", `C:\`+strings.Repeat("a", 107-rest+more))
		socket := m.path(qmpSocket)
		if err := m.checkFolder(); (err == nil) != ok {
			t.Errorf("%d bytes: %v", len(socket), err)
		}
		if _, err := net.Dial("unix", socket); errors.Is(err, syscall.EINVAL) == ok {
			t.Errorf("Windows says to %d bytes: %v", len(socket), err)
		}
	}
}

// cloud-init makes no user at all if Linux does not accept the name or has it already, and nobody could log in.
func TestUserNames(t *testing.T) {
	for _, name := range []string{"dev", "a", "_me", "first_last", "me-2", "ubuntu", strings.Repeat("a", 32)} {
		if err := checkUser(name); err != nil {
			t.Error(err)
		}
	}
	for _, name := range []string{"", "2me", "-me", "Me", "a b", "a:b", "a\nb", "root", "admin", "www-data", strings.Repeat("a", 33)} {
		if checkUser(name) == nil {
			t.Errorf("%q was accepted", name)
		}
	}
	useTempHome(t)
	if err := (&Machine{Name: "a", System: defaultSystem, User: "root"}).create(); err == nil || !strings.Contains(err.Error(), "root") {
		t.Error("vm new does not check it:", err)
	}
}

func TestSettingsSurviveARestart(t *testing.T) {
	useTempHome(t)
	want := Machine{Name: "dev", System: "debian", User: "me", CPUs: 2, MemoryMB: 2048, DiskGB: 20, SSHPort: 4242, Ports: map[int]int{8080: 80}}
	if err := os.MkdirAll(want.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := want.save(); err != nil {
		t.Fatal(err)
	}
	all, err := machines()
	if err != nil || len(all) != 1 || !reflect.DeepEqual(*all[0], want) {
		t.Fatalf("got %+v, %v", all, err)
	}
}

// Switching off only stops them, and programs can tell that from a machine that never had them.
func TestWhatIsSwitchedOffIsStillInstalled(t *testing.T) {
	useTempHome(t)
	for _, c := range []struct {
		m                  Machine
		docker, kubernetes bool
	}{
		{Machine{}, false, false},
		{Machine{Docker: true}, true, false}, // set up by an older vm
		{Machine{DockerInstalled: true}, true, false},
		{Machine{Docker: true, Kubernetes: true}, true, true},
		{Machine{DockerInstalled: true, KubernetesInstalled: true}, true, true},
		{Machine{Cluster: "kube", Joined: true}, false, true},
	} {
		s := c.m.outside()
		if s.DockerInstalled != c.docker || s.KubernetesInstalled != c.kubernetes {
			t.Errorf("%+v: got %v and %v", c.m, s.DockerInstalled, s.KubernetesInstalled)
		}
		if s.Docker != c.m.Docker || s.Kubernetes != c.m.Kubernetes {
			t.Errorf("%+v: it is on or off in another way: %v and %v", c.m, s.Docker, s.Kubernetes)
		}
	}
}

// A folder without settings is what an interrupted "vm new" leaves: it must not show up, and creating it again must work.
func TestHalfMadeMachineIsNotListed(t *testing.T) {
	useTempHome(t)
	if err := os.MkdirAll((&Machine{Name: "dev"}).path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	if all, err := machines(); err != nil || len(all) != 0 {
		t.Fatalf("got %v, %v", all, err)
	}
	if _, err := openMachine("dev"); err == nil {
		t.Fatal("opened a machine that was never finished")
	}
}

func TestMachinesCanBeDeletedAtOnce(t *testing.T) {
	useTempHome(t)
	config := filepath.Join(os.Getenv("USERPROFILE"), ".ssh", "config")
	if err := os.MkdirAll(filepath.Dir(config), 0o700); err != nil {
		t.Fatal(err)
	}
	for round := range 20 {
		if err := os.WriteFile(config, []byte("Host mine\n"), 0o600); err != nil {
			t.Fatal(err)
		}
		var all []*Machine
		for _, name := range []string{"a", "b", "c", "d"} {
			m := &Machine{Name: name, System: "debian", User: "me"}
			if err := errors.Join(os.MkdirAll(m.path(""), 0o700), os.WriteFile(m.path(hostKey), []byte("key\n"), 0o600), m.save()); err != nil {
				t.Fatal(err)
			}
			all = append(all, m)
		}
		if err := forAll(all, func(_ int, m *Machine) error { return m.remove() }); err != nil {
			t.Fatalf("round %d: %v", round, err)
		}
		if left := names(t, filepath.Join(dataDir(), "machines")); len(left) != 0 {
			t.Fatalf("round %d leaves %q", round, left)
		}
		if kept, err := os.ReadFile(config); err != nil || !strings.Contains(string(kept), "Host mine\n") {
			t.Fatalf("round %d: the user's file has %q now, %v", round, kept, err)
		}
	}
}

// Two QEMU processes on one disk image destroy it.
func TestLockKeepsOthersOut(t *testing.T) {
	path := filepath.Join(t.TempDir(), "lock")
	unlock, err := lockFile(path, 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := lockFile(path, 200*time.Millisecond); err == nil {
		t.Fatal("two holders at once")
	}
	time.AfterFunc(300*time.Millisecond, unlock)
	second, err := lockFile(path, 5*time.Second)
	if err != nil {
		t.Fatal("did not get the lock after it was released:", err)
	}
	second()
}

func TestDownloadRejectsADamagedImage(t *testing.T) {
	good := []byte("disk image")
	sum := fmt.Sprintf("%x", sha256.Sum256(good))
	served := []byte("disk imagE")
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/sums" {
			w.Write([]byte(strings.Repeat("0", 64) + " *other.img\n" + sum + " *linux.img\n"))
			return
		}
		w.Write(served)
	}))
	defer server.Close()
	useTempHome(t)

	linux := system{name: "linux", image: server.URL + "/linux.img", sums: server.URL + "/sums"}
	if path, err := linux.download(); err == nil {
		t.Fatal("accepted", path)
	}
	if left, _ := filepath.Glob(filepath.Join(cacheDir(), "*.img*")); len(left) != 1 || !strings.HasSuffix(left[0], ".lock") {
		t.Fatal("left behind:", left)
	}
	served = good
	path, err := linux.download()
	if err != nil {
		t.Fatal(err)
	}
	if b, _ := os.ReadFile(path); string(b) != string(good) {
		t.Fatalf("got %q", b)
	}
	server.Close()
	if _, err := linux.download(); err != nil {
		t.Fatal("downloads again although the image is there:", err)
	}
}

// Every system publishes its checksums in another way.
func TestPublishedSums(t *testing.T) {
	short, long := strings.Repeat("0a", 32), strings.Repeat("0b", 64)
	for list, want := range map[string]string{
		short + " *linux.img":                        short,
		"ffff  linux.img\n" + long + "  linux.img\n": long,
		"# linux.img: 5 bytes\nSHA256 (big-linux.img) = " + long + "\nSHA256 (linux.img) = " + short + "\n": short,
		long + "\n":                  long,
		long + "  other-linux.img\n": "",
		"":                           "",
	} {
		server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { w.Write([]byte(list)) }))
		got, err := system{image: "https://example.com/linux.img", sums: server.URL}.publishedSum()
		server.Close()
		if got != want || (err == nil) != (want != "") {
			t.Errorf("%q: got %q, %v", list, got, err)
		}
	}
}

// Whoever sits between could give any file, and a checksum that fits it.
func TestChecksumsComeOnlyOverHTTPS(t *testing.T) {
	useTempHome(t)
	newSite(t)
	files := map[string]string{
		"/linux.img":                  "image",
		"/sums":                       sumOf([]byte("image")) + "  linux.img\n",
		"/latest/download/latest.txt": "9.0.0\n" + sumOf([]byte("new")) + "  vm.exe\n",
	}
	mirror := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { w.Write([]byte(files[r.URL.Path])) }))
	defer mirror.Close()
	moved := map[string]bool{"/linux.img": true, "/sums": true, "/latest/download/latest.txt": true}
	publisher := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if moved[r.URL.Path] {
			http.Redirect(w, r, mirror.URL+r.URL.Path, http.StatusFound)
			return
		}
		w.Write([]byte(files[r.URL.Path]))
	}))
	defer publisher.Close()
	before := http.DefaultTransport
	defer func() { http.DefaultTransport = before }()
	http.DefaultTransport = publisher.Client().Transport

	linux := system{name: "linux", image: publisher.URL + "/linux.img", sums: publisher.URL + "/sums"}
	if _, err := linux.download(); err == nil || !strings.Contains(err.Error(), "not https") {
		t.Errorf("the checksum of an image: %v", err)
	}
	releases = publisher.URL
	if newest, _, err := newestRelease(); err == nil || !strings.Contains(err.Error(), "not https") {
		t.Errorf("the newest version: %q, %v", newest, err)
	}
	clear(moved)
	moved["/linux.img"] = true
	if _, err := linux.download(); err != nil {
		t.Error("the image has a checksum, it may come from a mirror:", err)
	}
	if newest, _, err := newestRelease(); err != nil || newest != "9.0.0" {
		t.Errorf("got %q, %v", newest, err)
	}
}

func TestUnknownSystemIsRefused(t *testing.T) {
	useTempHome(t)
	err := (&Machine{Name: "a", System: "windows", User: "me"}).create()
	if err == nil || !strings.Contains(err.Error(), "debian") {
		t.Fatal(err)
	}
}

// The machine trusts only our login key, and we trust only the host key it was given.
func TestSeedHoldsBothKeys(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev", User: "me"}
	if err := m.writeSeed(""); err != nil {
		t.Fatal(err)
	}
	b, err := os.ReadFile(m.path("seed/user-data"))
	if err != nil {
		t.Fatal(err)
	}
	body, ok := strings.CutPrefix(string(b), "#cloud-config\n")
	if !ok {
		t.Fatal("cloud-init ignores a file without the #cloud-config line")
	}
	var seed struct {
		Users []struct {
			Name string `json:"name"`
		} `json:"users"`
		Files []struct {
			Path        string `json:"path"`
			Content     string `json:"content"`
			Permissions string `json:"permissions"`
		} `json:"write_files"`
	}
	if err := json.Unmarshal([]byte(body), &seed); err != nil {
		t.Fatal(err)
	}
	public := func(private []byte) string {
		k, err := ssh.ParsePrivateKey(private)
		if err != nil {
			t.Fatal(err)
		}
		return string(ssh.MarshalAuthorizedKey(k.PublicKey()))
	}
	if seed.Users[0].Name != "me" {
		t.Errorf("the user is %q", seed.Users[0].Name)
	}
	host, accepted := seed.Files[0], seed.Files[1]
	login, _ := os.ReadFile(m.path(loginKey))
	if public(login) != accepted.Content || accepted.Path != "/etc/vm/authorized_keys" {
		t.Error("the login key is not the one the machine accepts")
	}
	pinned, _ := os.ReadFile(m.path(hostKey))
	if public([]byte(host.Content)) != string(pinned) || host.Path != "/etc/vm/host_ed25519" || host.Permissions != "0600" {
		t.Error("the pinned host key is not the one the machine gets, or others in the machine can read it")
	}
	if b, _ := os.ReadFile(m.path("seed/vm-run")); !bytes.Equal(b, vmRun) {
		t.Error("the machine does not get the program that answers us")
	}
}

// QEMU and the machine, seen from vm.exe: the port that comes through the line is called, or QEMU ends.
func TestMachineCallsBack(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev"}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	l, err := net.Listen("unix", m.path(sshSocket))
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	var port string
	go func() {
		line, _ := l.Accept()
		port, _ = bufio.NewReader(line).ReadString('\n')
		port = strings.TrimSpace(port)
		c, err := net.Dial("tcp", "127.0.0.1:"+port)
		if err == nil {
			fmt.Fprint(c, "SSH")
			c.Close()
		}
		line, _ = l.Accept()
		line.Close()
	}()

	c, err := m.reach(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if b, _ := io.ReadAll(c); string(b) != "SSH" {
		t.Errorf("the machine said %q", b)
	}
	if c, err := net.Dial("tcp", "127.0.0.1:"+port); err == nil {
		c.Close()
		t.Error("the port is still open")
	}

	begin := time.Now()
	if _, err := m.reach(t.Context()); err == nil || time.Since(begin) > 5*time.Second {
		t.Errorf("QEMU has ended, noticed after %v: %v", time.Since(begin), err)
	}
}

func TestCommandLine(t *testing.T) {
	for want, args := range map[string][]string{
		"ls | wc -l":           {"ls | wc -l"},
		`'echo' '$HOME' 'a b'`: {"echo", "$HOME", "a b"},
		`'echo' 'it'\''s'`:     {"echo", "it's"},
	} {
		if got := commandLine(args); got != want {
			t.Errorf("%q: got %s, want %s", args, got, want)
		}
	}
}

func TestConsoleKeysBecomeUTF8(t *testing.T) {
	var r consoleReader
	var got []byte
	keys := utf16.Encode([]rune("中文\x1a😀!"))
	for _, k := range keys {
		r.add([]uint16{k})
		got = append(got, r.ready...)
	}
	if string(got) != "中文\x1a😀!" {
		t.Errorf("got %q", got)
	}
}

func TestStopFindsNothingToStop(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev"}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := m.stop(false); err != nil {
		t.Fatal(err)
	}
	if m.running() {
		t.Fatal("a machine without QEMU counts as running")
	}
}

// A machine that looks switched off is started a second time, and two QEMUs break its disk.
func TestBusyMachineCountsAsRunning(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev"}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	s, err := windows.Socket(windows.AF_UNIX, windows.SOCK_STREAM, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer windows.Closesocket(s)
	if err := errors.Join(windows.Bind(s, &windows.SockaddrUnix{Name: m.path(qmpSocket)}), windows.Listen(s, 1)); err != nil {
		t.Fatal(err)
	}
	for i := range 1000 {
		c, err := net.Dial("unix", m.path(qmpSocket))
		if err != nil {
			t.Logf("%d connections wait, then: %v", i, err)
			break
		}
		defer c.Close()
	}
	if !m.running() {
		t.Fatal("it looks switched off while others wait")
	}
}

// QEMU on Windows keeps a handle of every connection until it ends, so it is only asked when there is a reason to.
func TestQEMUIsAskedOnlyInNeed(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev"}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	l, err := net.Listen("unix", m.path(qmpSocket))
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	asked := make(chan string, 10)
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			lines := bufio.NewScanner(c)
			lines.Scan()
			lines.Scan()
			asked <- lines.Text()
			fmt.Fprintln(c, `{"return":{}} {"return":{"status":"io-error"}}`)
			c.Close()
		}
	}()

	defer lastAnswer.Store(nil)
	lastAnswer.Store(new(time.Now()))
	m.goOnIfDiskFull()
	if len(asked) != 0 {
		t.Errorf("QEMU got %s", <-asked)
	}

	lastAnswer.Store(new(time.Now().Add(-time.Minute)))
	m.goOnIfDiskFull()
	if len(asked) != 2 || !strings.Contains(<-asked, "query-status") || !strings.Contains(<-asked, `"cont"`) {
		t.Error("a machine that waits for disk space was not told to go on")
	}
}

// The same while it starts: a slow machine takes minutes, and each command that waits for the login asks.
func TestWaitForTheLoginRarelyAsksQEMU(t *testing.T) {
	useTempHome(t)
	m := saved(t, "dev")
	l, err := net.Listen("unix", m.path(qmpSocket))
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	var asked atomic.Int32
	go func() {
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			asked.Add(1)
			c.Close()
		}
	}()
	qemu := running(t, filepath.Join(t.TempDir(), qemuProgram))
	m.started(t, qemu)

	ctx, giveUp := context.WithCancelCause(t.Context())
	go m.watchStart(ctx, giveUp)
	time.Sleep(3500 * time.Millisecond)
	if n := asked.Load(); n != 0 || ctx.Err() != nil {
		t.Errorf("%d connections in 3 seconds, %v", n, context.Cause(ctx))
	}
	qemu.Process.Kill()
	select {
	case <-ctx.Done():
	case <-time.After(5 * time.Second):
	}
	if err := context.Cause(ctx); err == nil || !strings.Contains(err.Error(), "stopped while starting") {
		t.Errorf("QEMU ended, and the wait goes on: %v", err)
	}
}

// Another program may have taken the port while the machine was off.
func TestPortInUseIsNoticed(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	port := l.Addr().(*net.TCPAddr).Port
	if portFree(port) {
		t.Error("a port in use counts as free")
	}
	l.Close()
	if !portFree(port) {
		t.Error("a free port counts as in use")
	}
}

// ssh.exe and VS Code take what is written here. The config folder keeps the public key of every machine.
func TestSSHConfigLeadsThroughUs(t *testing.T) {
	useTempHome(t)
	for _, name := range []string{"dev", "work"} {
		m := &Machine{Name: name, User: "me"}
		if err := errors.Join(m.writeSeed(""), m.save()); err != nil {
			t.Fatal(err)
		}
	}
	if err := writeSSHConfig(); err != nil {
		t.Fatal(err)
	}
	config, _ := os.ReadFile(filepath.Join(dataDir(), "ssh_config"))
	known, _ := os.ReadFile(filepath.Join(configDir(), "known_hosts"))
	exe, _ := os.Executable()
	for _, name := range []string{"dev", "work"} {
		if want := fmt.Sprintf("Host vm-%s\n  ProxyCommand \"%s\" connect %[1]s\n", name, filepath.ToSlash(exe)); !strings.Contains(string(config), want) {
			t.Errorf("no %q in\n%s", want, config)
		}
		key, _ := os.ReadFile((&Machine{Name: name}).path(hostKey))
		if want := "vm-" + name + " " + string(key); !strings.Contains(string(known), want) {
			t.Errorf("no %q in\n%s", want, known)
		}
	}
}

// The file belongs to the user: what is in it stays, and it does not grow with every start.
func TestUserSSHConfigIsKept(t *testing.T) {
	useTempHome(t)
	path := filepath.Join(os.Getenv("USERPROFILE"), ".ssh", "config")
	if err := includeInUserConfig("C:/a/ssh_config"); err != nil {
		t.Fatal("without a config file:", err)
	}
	const include = "Include \"C:/a/ssh_config\" \"/c/a/ssh_config\"\r\n\r\n"
	for old, want := range map[string]string{
		"Host x\n  User y\n":                          include + "Host x\n  User y\n",
		"\xef\xbb\xbfHost x\r\n  Port 1":              "\xef\xbb\xbf" + include + "Host x\r\n  Port 1",
		"Include \"C:/a/ssh_config\"\r\n\r\nHost x\n": include + "Host x\n",
	} {
		if err := os.WriteFile(path, []byte(old), 0o600); err != nil {
			t.Fatal(err)
		}
		for range 2 {
			if err := includeInUserConfig("C:/a/ssh_config"); err != nil {
				t.Fatal(err)
			}
		}
		if got, _ := os.ReadFile(path); string(got) != want {
			t.Errorf("got %q, want %q", got, want)
		}
	}
}

func useFilesOnC(t *testing.T) *sftp.Client {
	toServer, fromClient := io.Pipe()
	toClient, fromServer := io.Pipe()
	server, err := sftp.NewServer(newFilesOnC(toServer, fromServer))
	if err != nil {
		t.Fatal(err)
	}
	go func() { server.Serve(); fromServer.Close() }()
	client, err := sftp.NewClientPipe(toClient, fromClient)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { client.Close() })
	return client
}

// sshfs may ask to remove a folder before it asks to close it, and Windows removes no folder that is open.
func TestFolderOnCIsRemovedOnceItIsClosed(t *testing.T) {
	client := useFilesOnC(t)
	folder := filepath.Join(t.TempDir(), "a b")
	name := "/" + filepath.ToSlash(folder)
	for _, open := range []time.Duration{0, 100 * time.Millisecond} {
		if err := os.Mkdir(folder, 0o700); err != nil {
			t.Fatal(err)
		}
		f, err := os.Open(folder)
		if err != nil {
			t.Fatal(err)
		}
		time.AfterFunc(open, func() { f.Close() })
		if err := client.RemoveDirectory(name); err != nil {
			t.Errorf("open for %v: %v", open, err)
		}
		if _, err := os.Stat(folder); !errors.Is(err, fs.ErrNotExist) {
			t.Fatalf("open for %v, the folder is still there: %v", open, err)
		}
	}
	if err := client.RemoveDirectory(name); !errors.Is(err, fs.ErrNotExist) {
		t.Errorf("without the folder: %v", err)
	}

	if err := os.MkdirAll(filepath.Join(folder, "in"), 0o700); err != nil {
		t.Fatal(err)
	}
	begin := time.Now()
	if err := client.RemoveDirectory(name); err == nil || time.Since(begin) > 500*time.Millisecond {
		t.Errorf("with something in the folder: %v after %v", err, time.Since(begin))
	}
	in, err := os.Open(filepath.Join(folder, "in"))
	if err != nil {
		t.Fatal(err)
	}
	defer in.Close()
	answered := make(chan error)
	go func() { answered <- client.RemoveDirectory(name + "/in") }()
	begin = time.Now()
	for range 20 {
		if _, err := client.Stat(name); err != nil {
			t.Fatal(err)
		}
	}
	if took := time.Since(begin); took > 500*time.Millisecond {
		t.Errorf("another request waited %v", took)
	}
	if err := <-answered; err == nil {
		t.Error("a folder that stays open was removed")
	}
}

// Without it fish and zsh do not run Windows programs, and git ignores hooks on C:.
func TestFilesOnCAreExecutable(t *testing.T) {
	client := useFilesOnC(t)
	path := filepath.Join(t.TempDir(), "a.exe")
	content := []byte("MZ")
	if err := os.WriteFile(path, content, 0o600); err != nil {
		t.Fatal(err)
	}
	name := "/" + filepath.ToSlash(path)
	for range 3 {
		f, err := client.Open(name)
		if err != nil {
			t.Fatal(err)
		}
		if got, err := io.ReadAll(f); err != nil || !bytes.Equal(got, content) {
			t.Fatalf("got %v, %v", got, err)
		}
		f.Close()
		info, err := client.Stat(name)
		if err != nil {
			t.Fatal(err)
		}
		if info.Mode() != 0o777 || info.Size() != int64(len(content)) {
			t.Fatalf("got %v and %d bytes", info.Mode(), info.Size())
		}
	}
}

// Scripts edited on Windows often have CRLF line ends, and bash fails on them with strange messages.
func TestInitScriptLineEnds(t *testing.T) {
	path := filepath.Join(t.TempDir(), "init.sh")
	if err := os.WriteFile(path, []byte("echo a\r\necho b\r\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	s, err := readInitScript(path)
	if err != nil || string(s.content) != "echo a\necho b\n" {
		t.Fatalf("got %q, %v", s.content, err)
	}
}

// A script that failed, or was cut off with its window or with the power, must be easy to run again. While it still
// runs, a second one would get in its way.
func TestInitScriptIsUnfinishedUntilItReachedItsEnd(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev"}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := m.save(); err != nil {
		t.Fatal(err)
	}
	want := func(state string) {
		t.Helper()
		saved, err := openMachine("dev")
		if err != nil || saved.initState() != state {
			t.Errorf("got %q instead of %q: %+v, %v", saved.initState(), state, saved, err)
		}
	}
	want("")
	const script = `C:\a b\init.sh`
	end, err := m.beginInit(script)
	if err != nil {
		t.Fatal(err)
	}
	want("running")
	if _, err := m.beginInit(script); err == nil {
		t.Error("it runs twice at the same time")
	}
	end()
	want("unfinished")
	if err := m.saveInit(script, true); err != nil {
		t.Fatal(err)
	}
	want("done")
	if saved, _ := openMachine("dev"); saved.InitScript != script {
		t.Errorf("remembered %q", saved.InitScript)
	}
}

func TestSizes(t *testing.T) {
	for in, want := range map[string]int{"4G": 4096, "4gb": 4096, "1536M": 1536, "512mb": 512} {
		if got, err := megabytes(in); err != nil || got != want {
			t.Errorf("%s: got %d, %v", in, got, err)
		}
	}
	for _, in := range []string{"", "4", "G", "-1G", "1.5G", "4T", "99999999999999999999G"} {
		if got, err := megabytes(in); err == nil {
			t.Errorf("%q was read as %d MB", in, got)
		}
	}
}

// A wrong size must leave the machine as it was: a smaller disk loses files, and with 0 CPUs it does not start.
func TestSetRefusesWhatCannotWork(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev", CPUs: 2, MemoryMB: 2048, DiskGB: 20}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := m.save(); err != nil {
		t.Fatal(err)
	}
	for _, args := range []string{"", "--cpu 0", "--cpu -1", "--cpu 9999", "--cpu x", "--mem 100M", "--mem 4", "--disk 19G", "--disk 20481M", "--cpu 1 more"} {
		if err := m.set(strings.Fields(args)); err == nil {
			t.Errorf("%q was accepted", args)
		}
	}
	if saved, err := openMachine("dev"); err != nil || !reflect.DeepEqual(saved, m) || m.CPUs != 2 {
		t.Errorf("the settings changed: %+v, %v", saved, err)
	}
	if err := m.set([]string{"--cpu", "1", "--mem=1G"}); err != nil {
		t.Fatal(err)
	}
	if saved, err := openMachine("dev"); err != nil || saved.CPUs != 1 || saved.MemoryMB != 1024 || saved.DiskGB != 20 {
		t.Errorf("got %+v, %v", saved, err)
	}
}

// Taking memory from a machine that works, or that needs it, only makes it slow: it has to read everything back.
func TestMemoryIsReturnedOnlyWhenUnused(t *testing.T) {
	for _, c := range []struct {
		what                   string
		use                    memoryUse
		idle                   time.Duration
		kept, left             int
		returnable, idleCaches bool
	}{
		{"idle, a big program ended", memoryUse{0, 0, 2000, 1700, 100, 1800}, 0, 0, 0, true, false},
		{"what stays for an hour", memoryUse{0, 0, 2000, 1700, 100, 850}, 59 * time.Minute, 0, 30, false, false},
		{"and then goes as well", memoryUse{0, 0, 2000, 1700, 100, 850}, time.Hour, 0, 30, true, false},
		{"the same while it works", memoryUse{0.9, 0.9, 2000, 1700, 100, 1800}, 0, 0, 0, false, false},
		{"idle, but the memory is in use", memoryUse{0, 0, 2000, 300, 100, 1800}, time.Hour, 0, 0, false, false},
		{"already returned", memoryUse{0, 0, 2000, 1700, 100, 60}, time.Hour, 0, 0, false, false},
		{"idle for minutes, files in the cache", memoryUse{0, 0, 2000, 300, 1400, 1800}, 0, 0, 0, false, true},
		{"it worked a minute ago", memoryUse{0, 0.4, 2000, 300, 1400, 1800}, 0, 0, 0, false, false},
		{"QEMU itself needs more than the rest", memoryUse{0, 0, 2000, 1700, 100, 700}, time.Hour, 0, 350, false, false},
		{"another program ended after that", memoryUse{0, 0, 2000, 1700, 100, 1200}, time.Hour, 0, 350, true, false},
		{"the rest of the cache cannot be dropped", memoryUse{0, 0, 2000, 900, 600, 1200}, time.Hour, 600, 0, false, false},
	} {
		if got := c.use.returnable(c.idle, c.left); got != c.returnable {
			t.Errorf("%s: returnable is %v", c.what, got)
		}
		if got := c.use.cacheIsIdle(c.kept); got != c.idleCaches {
			t.Errorf("%s: cacheIsIdle is %v", c.what, got)
		}
	}
}

// Addresses from 4 GB on are what QEMU keeps after the first 3 GB.
func TestFreePartsOfTheMemory(t *testing.T) {
	flags := make([]byte, (4*gb/pageSize+3)*8)
	for _, page := range []int{1, 2, 5, 4*gb/pageSize + 1, 4*gb/pageSize + 2} {
		binary.LittleEndian.PutUint64(flags[page*8:], freePage|1<<3)
	}
	binary.LittleEndian.PutUint64(flags[3*8:], ^uint64(freePage))
	want := []part{{pageSize, 2 * pageSize}, {5 * pageSize, pageSize}, {3*gb + pageSize, 2 * pageSize}}
	if got, err := freeParts(bytes.NewReader(flags)); err != nil || !slices.Equal(got, want) {
		t.Errorf("got %v, %v", got, err)
	}
	if _, err := freeParts(bytes.NewReader(flags[:12])); err == nil {
		t.Error("half a page is not an error")
	}
}

// Linux may take a page that was free a moment ago, so its content must stay.
func TestMemoryThatIsTakenAwayKeepsItsContent(t *testing.T) {
	const size = 300 << 20
	at, err := windows.VirtualAlloc(0, size, windows.MEM_COMMIT|windows.MEM_RESERVE, windows.PAGE_READWRITE)
	if err != nil {
		t.Fatal(err)
	}
	defer windows.VirtualFree(at, 0, windows.MEM_RELEASE)
	memory := unsafe.Slice((*byte)(unsafe.Add(unsafe.Pointer(nil), at)), size)
	for i := range memory {
		memory[i] = byte(i >> 12)
	}
	self := windows.CurrentProcess()
	if found, err := biggestRegion(self); err != nil || found != at {
		t.Fatalf("got %x, %v, want %x", found, err, at)
	}
	before, err := workingSetMB(self)
	if err != nil {
		t.Fatal(err)
	}
	if err := takeAway(self, at+size/2, size/2); err != nil {
		t.Fatal(err)
	}
	after, err := workingSetMB(self)
	if err != nil || after > before-140 || after < before-160 {
		t.Errorf("%d MB, and %d MB after 150 MB were taken away, %v", before, after, err)
	}
	for i := range memory {
		if memory[i] != byte(i>>12) {
			t.Fatalf("byte %d is not what it was", i)
		}
	}
}

// Copying a big disk takes a while, so it must be worth it.
func TestDiskIsCopiedOnlyWhenItPays(t *testing.T) {
	const clustersPerGB = gb / clusterSize
	for _, c := range []struct{ sizeGB, usedGB, wasteGB int64 }{
		{3, 1, 2}, {2, 2, 0}, {17, 15, 0}, {20, 15, 5},
	} {
		d := diskCheck{Size: c.sizeGB * gb, Clusters: c.usedGB * clustersPerGB}
		if got := d.waste(); got != c.wasteGB*gb {
			t.Errorf("%d GB with %d GB used: %d bytes of waste", c.sizeGB, c.usedGB, got)
		}
	}
}

func TestListeningPorts(t *testing.T) {
	got := listeningPorts("00000000:0016 00000000:14EB 0100007F:1F90 3500007F:0035 00000000000000000000000000000000:0BB8 00000000000000000000000001000000:0BB9 0F02000A:0400 ")
	if want := map[int]int{8080: 8080, 3000: 3000, 3001: 3001}; !reflect.DeepEqual(got, want) {
		t.Errorf("got %v, want %v", got, want)
	}
}

func TestPortsOfKubernetesItselfStayInTheMachine(t *testing.T) {
	const report = "0100007F:192B 00000000:192C 00000000:280A 00000000:1F90"
	m := &Machine{Ports: map[int]int{9000: 90}}
	if got, want := m.wantedPorts(report), (map[int]int{6443: 6443, 6444: 6444, 10250: 10250, 8080: 8080, 9000: 90}); !reflect.DeepEqual(got, want) {
		t.Errorf("without Kubernetes: got %v, want %v", got, want)
	}
	for _, m := range []*Machine{{Kubernetes: true}, {Cluster: "kube"}, {Kubernetes: true, Ports: map[int]int{10250: 10250}}} {
		want := map[int]int{6443: 6443, 8080: 8080}
		maps.Copy(want, m.Ports)
		if got := m.wantedPorts(report); !reflect.DeepEqual(got, want) {
			t.Errorf("%+v: got %v, want %v", m, got, want)
		}
	}
}

// Windows lets us listen at 127.0.0.1 while a program has the port at 0.0.0.0, and then localhost leads to us instead of to it.
func TestPortsOfWindowsProgramsAreLeftAlone(t *testing.T) {
	const ipv6Only = 27
	for _, c := range []struct {
		name     string
		family   int
		address  windows.Sockaddr
		ipv6Only int
	}{
		{"127.0.0.1", windows.AF_INET, &windows.SockaddrInet4{Addr: [4]byte{127, 0, 0, 1}}, 0},
		{"0.0.0.0", windows.AF_INET, &windows.SockaddrInet4{}, 0},
		{"[::1]", windows.AF_INET6, &windows.SockaddrInet6{Addr: [16]byte{15: 1}}, 1},
		{"[::]", windows.AF_INET6, &windows.SockaddrInet6{}, 0},
		{"[::], IPv6 only", windows.AF_INET6, &windows.SockaddrInet6{}, 1},
	} {
		s, err := windows.Socket(c.family, windows.SOCK_STREAM, 0)
		if err != nil {
			t.Fatal(err)
		}
		if c.family == windows.AF_INET6 {
			if err := windows.SetsockoptInt(s, windows.IPPROTO_IPV6, ipv6Only, c.ipv6Only); err != nil {
				t.Fatal(err)
			}
		}
		if err := windows.Bind(s, c.address); err != nil {
			t.Fatal(err)
		}
		address, err := windows.Getsockname(s)
		if err != nil {
			t.Fatal(err)
		}
		port := 0
		switch a := address.(type) {
		case *windows.SockaddrInet4:
			port = a.Port
		case *windows.SockaddrInet6:
			port = a.Port
		}
		if f := forward(nil, port, port, nil); f.Problem == "" {
			t.Errorf("took port %d from a program that has it at %s", port, c.name)
			f.close()
		}
		windows.Closesocket(s)
		if f := forward(nil, port, port, nil); f.Problem != "" || len(f.listeners) != 2 {
			t.Errorf("port %d is free again, but: %s", port, f.Problem)
		} else {
			f.close()
		}
	}
}

func TestPortsAreAddedAndRemoved(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev"}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := m.save(); err != nil {
		t.Fatal(err)
	}
	for _, args := range []string{"80", "x:80", "8080:", "0:80", "8080:0", "70000:80", "8080:80 --remove", "--remove", "8080 --remove"} {
		if err := m.port(strings.Fields(args)); err == nil {
			t.Errorf("%q was accepted", args)
		}
	}
	other := &Machine{Name: "dev"}
	for _, step := range []struct {
		m    *Machine
		args string
		want map[int]int
	}{
		{m, "8080:80", map[int]int{8080: 80}},
		{other, "5000:5001", map[int]int{8080: 80, 5000: 5001}},
		{other, "8080 --remove", map[int]int{5000: 5001}},
		{m, "8080:81", map[int]int{8080: 81, 5000: 5001}},
	} {
		if err := step.m.port(strings.Fields(step.args)); err != nil {
			t.Fatal(err)
		}
		if saved, err := openMachine("dev"); err != nil || !maps.Equal(saved.Ports, step.want) {
			t.Errorf("after %q: %v, %v", step.args, saved.Ports, err)
		}
	}
}

// Each seen once in about a hundred starts: the boot stops for good at the end of these lines, and only a new start helps.
func TestHangingStartIsNoticed(t *testing.T) {
	useTempHome(t)
	m := &Machine{Name: "dev"}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	const hanging = "[    1.69] smp: Bringing up secondary CPUs ...\r\n[    1.69] smpboot: x86: Booting SMP configuration:\r\n"
	const starts = hanging + "[    1.72] .... node  #0, CPUs:      #1\r\n"
	for log, want := range map[string]struct{ waits, crashed bool }{
		"":      {},
		hanging: {waits: true},
		starts:  {},
		starts + "[    3.49] Oops: int3: 0000 [#1] SMP NOPTI\r\n[    3.57] Kernel panic - not syncing: Fatal exception in interrupt\r\n[    7.77] Shutting down cpus with NMI\r\n": {crashed: true},
	} {
		if err := os.WriteFile(m.path("serial.log"), []byte(log), 0o600); err != nil {
			t.Fatal(err)
		}
		if waits, crashed := m.waitsForCPU(), m.crashed(); waits != want.waits || crashed != want.crashed {
			t.Errorf("%q: waits %v, crashed %v", log, waits, crashed)
		}
	}
}

// PowerShell lists nothing at all when a folder has one name that Windows does not allow.
func TestNamesForWindows(t *testing.T) {
	for name, want := range map[string]bool{
		"a.txt": true, "中文 檔案": true, ".bashrc": true, "a'b&c#d%": true,
		"a:b": false, "q?": false, `back\slash`: false, "tab\t": false, "dot.": false, "space ": false, "<a>": false,
	} {
		if got := validInWindows(name); got != want {
			t.Errorf("%q: got %v", name, got)
		}
	}
}

// Two machines with the same letter would take the drive from each other.
func TestEveryMachineHasItsOwnDrive(t *testing.T) {
	useTempHome(t)
	for _, want := range []string{"V:", "W:", "X:"} {
		letter, err := newDrive()
		if err != nil || letter != want {
			t.Fatalf("got %s, %v, want %s", letter, err, want)
		}
		m := &Machine{Name: "m" + strings.ToLower(letter[:1]), Drive: letter}
		if err := os.MkdirAll(m.path(""), 0o700); err != nil {
			t.Fatal(err)
		}
		if err := m.save(); err != nil {
			t.Fatal(err)
		}
	}
}

type fakeDisk struct{ sftp.FileCmder }

func (fakeDisk) StatVFS(*sftp.Request) (*sftp.StatVFS, error) {
	return &sftp.StatVFS{Frsize: 4096, Blocks: 1000, Bfree: 500, Bavail: 100}, nil
}

func fakeFiles(t *testing.T) *guestFiles {
	near, far := net.Pipe()
	files := sftp.InMemHandler()
	files.FileCmd = fakeDisk{files.FileCmd}
	go sftp.NewRequestServer(far, files).Serve()
	client, err := sftp.NewClientPipe(near, near)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { client.Close() })
	if err := client.MkdirAll("/home/dev"); err != nil {
		t.Fatal(err)
	}
	g := &guestFiles{used: make(chan string, 9)}
	g.client.Store(client)
	return g
}

// Windows empties a file before it sends the new content, and many programs do not hear that this failed.
func TestAFileThatMayNotFitIsRefusedAndTheOldOneStays(t *testing.T) {
	g := fakeFiles(t)
	f, err := g.client.Load().Create("/home/dev/old")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := f.Write([]byte("precious")); err != nil {
		t.Fatal(err)
	}
	f.Close()
	for _, method := range []string{"LOCK", "PUT"} {
		w := httptest.NewRecorder()
		g.handler("/secret/dev").ServeHTTP(w, httptest.NewRequest(method, "/secret/dev/home/dev/old", nil))
		if info, err := g.client.Load().Stat("/home/dev/old"); w.Code != http.StatusInsufficientStorage || err != nil || info.Size() != 8 {
			t.Errorf("%s: %d, %v, %v", method, w.Code, info, err)
		}
	}
}

// Explorer shows the size of drive C when the top folder does not say that it knows its own,
// and it does not see new files in an open folder when we do not know which one that is.
func TestDriveTellsItsSizeAndWhatIsOpen(t *testing.T) {
	g := fakeFiles(t)
	ask := func(path, depth string) (int, string) {
		r := httptest.NewRequest("PROPFIND", path, nil)
		r.Header.Set("Depth", depth)
		w := httptest.NewRecorder()
		g.handler("/secret/dev").ServeHTTP(w, r)
		return w.Code, w.Body.String()
	}

	if code, answer := ask("/", "0"); code != http.StatusMultiStatus || !strings.Contains(answer, "<D:availablespace>409600</D:availablespace><D:totalspace>4096000</D:totalspace>") {
		t.Errorf("the size: %d %s", code, answer)
	}
	if code, _ := ask("/home", "0"); code != http.StatusNotFound {
		t.Errorf("without the secret: %d", code)
	}
	if _, answer := ask("/secret/dev", "0"); !strings.Contains(answer, "D:availablespace") || !strings.Contains(answer, "D:totalspace") {
		t.Errorf("the top folder: %s", answer)
	}
	if _, answer := ask("/secret/dev/home", "1"); strings.Contains(answer, "space") || !strings.Contains(answer, "/secret/dev/home/dev/") {
		t.Errorf("a folder: %s", answer)
	}
	ask("/secret/dev/mnt/c/Users", "1")
	close(g.used)
	var used []string
	for line := range g.used {
		used = append(used, line)
	}
	if !slices.Equal(used, []string{`read "/"`, `listed "/home"`}) {
		t.Errorf("told the machine %q", used)
	}
}

// A file that looks writable but is not: programs save it, and what was saved is lost without a word.
func TestFilesOfOthersAreReadOnly(t *testing.T) {
	groups := []string{"1000", "27"}
	for _, c := range []struct {
		uid, gid, mode uint32
		want           bool
	}{
		{1000, 1000, 0o644, true},
		{1000, 1000, 0o444, false},
		{0, 0, 0o644, false},
		{0, 27, 0o664, true},
		{0, 27, 0o644, false},
		{0, 33, 0o664, false},
		{0, 0, 0o666, true},
	} {
		if got := writable(&sftp.FileStat{UID: c.uid, GID: c.gid, Mode: c.mode}, groups); got != c.want {
			t.Errorf("%+v: got %v", c, got)
		}
	}
}

// noticesOf returns what programs hear while do runs.
func noticesOf(t *testing.T, do func()) string {
	t.Helper()
	stderr := os.Stderr
	defer func() { asJSON, os.Stderr = false, stderr }()
	f, err := os.Create(filepath.Join(t.TempDir(), "notices"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	asJSON, os.Stderr = true, f
	do()
	b, err := os.ReadFile(f.Name())
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

// VDITerm shows its own words for an error it knows by its code, and a line it cannot read would be lost.
func TestProgramsGetOneNoticePerLine(t *testing.T) {
	told := noticesOf(t, func() {
		tell("starting", "starting %s", "dev")
		download := &progress{code: "qemu", total: 1000, live: true}
		for range 25 {
			download.Write(make([]byte, 1))
		}
		download.Write(make([]byte, 975))
		tellError(fmt.Errorf("outer: %w", problemf("memory", "two\nlines")))
		tellError(errUsage)
	})
	want := `{"event":"starting","text":"starting dev"}
{"event":"downloading","code":"qemu","percent":0}
{"event":"downloading","code":"qemu","percent":1}
{"event":"downloading","code":"qemu","percent":2}
{"event":"downloading","code":"qemu","percent":100}
{"event":"error","code":"memory","text":"outer: two\nlines"}
{"event":"error","code":"usage","text":"usage"}
`
	if told != want {
		t.Errorf("got %s", told)
	}
}

func TestSizeOptions(t *testing.T) {
	var script string
	m := Machine{CPUs: 2, MemoryMB: 2048, DiskGB: 20}
	flags, err := m.sizeFlags(strings.Fields("--cpu 1 --mem 1536M --disk 40G --user me --init a.sh -- sh -c x"), smallestDiskGB, m.newFlags(&script))
	if err != nil || m.User != "me" || m.CPUs != 1 || m.MemoryMB != 1536 || m.DiskGB != 40 || script != "a.sh" || strings.Join(flags.Args(), " ") != "sh -c x" {
		t.Errorf("got %+v, %q, %v", m, script, err)
	}
	for _, args := range []string{"--cpu 0", "--cpu 9999", "--mem 100M", "--mem 4", "--disk 4G", "--disk 20500M", "--init", "--nothing"} {
		m := Machine{CPUs: 2, MemoryMB: 2048, DiskGB: 20}
		if _, err := m.sizeFlags(strings.Fields(args), smallestDiskGB, m.newFlags(&script)); err == nil {
			t.Errorf("%q was accepted", args)
		}
	}
	if _, err := m.sizeFlags(strings.Fields("--disk 39G"), m.DiskGB, nil); err == nil {
		t.Error("the disk would get smaller")
	}
}

func TestFirmwareIsFoundUnderAnyUserName(t *testing.T) {
	t.Setenv("XDG_DATA_HOME", `C:\Users\王小明\.local\share`)
	m := Machine{Name: "dev"}
	if got, want := m.firmware(unpackedQEMU()), `..\..\`+filepath.Base(unpackedQEMU())+`\share\qemu`; got != want {
		t.Errorf("got %s, want %s", got, want)
	}
	if got, want := m.firmware(`D:\qemu`), `D:\qemu\share\qemu`; got != want {
		t.Errorf("got %s, want %s", got, want)
	}
}
