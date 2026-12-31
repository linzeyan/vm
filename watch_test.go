package main

import (
	"bufio"
	"bytes"
	"encoding/json/v2"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"testing"
	"time"
)

// saved is a machine that is off.
func saved(t *testing.T, name string) *Machine {
	t.Helper()
	m := &Machine{Name: name, System: "ubuntu", User: "me", CPUs: 2, MemoryMB: 2048, DiskGB: 20, Ports: map[int]int{8080: 80}}
	if err := os.MkdirAll(m.path(""), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := m.save(); err != nil {
		t.Fatal(err)
	}
	return m
}

// started writes down that a program is the QEMU of a machine, as QEMU does.
func (m *Machine) started(t *testing.T, program *exec.Cmd) {
	t.Helper()
	if err := os.WriteFile(m.path("pid"), []byte(strconv.Itoa(program.Process.Pid)), 0o600); err != nil {
		t.Fatal(err)
	}
}

func looked(t *testing.T, w *watcher) (raw []byte, all []status) {
	t.Helper()
	raw, err := w.look()
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(raw, &all); err != nil {
		t.Fatal(err)
	}
	return raw, all
}

func TestWatchSeesMachinesFromOutside(t *testing.T) {
	useTempHome(t)
	m := saved(t, "dev")
	w := &watcher{qemus: map[string]*qemuSeen{}}
	first, all := looked(t, w)
	if s := all[0]; s.State != "stopped" || s.User != "me" || s.Folder != m.path("") || len(s.Ports) != 1 || !s.Ports[0].Added {
		t.Errorf("a machine that is off: %+v", s)
	}
	if again, _ := looked(t, w); !bytes.Equal(first, again) {
		t.Errorf("nothing changed, but %s became %s", first, again)
	}

	qemu := running(t, filepath.Join(t.TempDir(), qemuProgram))
	m.started(t, qemu)
	ports := `[{"windows":3000,"machine":3000,"problem":""},{"windows":8080,"machine":80,"problem":""}]`
	if err := os.WriteFile(m.path(portsFile), []byte(ports), 0o600); err != nil {
		t.Fatal(err)
	}
	_, all = looked(t, w)
	if s := all[0]; s.State != "running" || s.HeldMB == 0 || s.Resized || len(s.Ports) != 2 || s.Ports[0].Added || !s.Ports[1].Added {
		t.Errorf("a machine that is on: %+v", s)
	}

	qemu.Process.Kill()
	qemu.Wait()
	if _, all = looked(t, w); all[0].State != "stopped" || len(w.qemus) != 0 {
		t.Errorf("its QEMU ended: %+v", all[0])
	}
	if err := os.RemoveAll(m.path("")); err != nil {
		t.Fatal(err)
	}
	if raw, _ := looked(t, w); string(raw) != "[]" {
		t.Errorf("it was deleted: %s", raw)
	}
}

// After Windows starts again, the number in an old pid file can be that of any program.
func TestAnotherProgramIsNotTakenForQEMU(t *testing.T) {
	useTempHome(t)
	m := saved(t, "dev")
	opens := func(what string, want bool) {
		t.Helper()
		process, err := m.openQEMU()
		if (err == nil) != want {
			t.Errorf("%s: %v", what, err)
		}
		if err == nil {
			(&qemuSeen{process: process}).close()
		}
	}
	opens("no pid file", false)
	m.started(t, running(t, filepath.Join(t.TempDir(), "other.exe")))
	opens("a program that is not QEMU", false)
	m.started(t, running(t, filepath.Join(t.TempDir(), qemuProgram)))
	opens("its QEMU", true)
	for _, age := range []time.Duration{time.Hour, -time.Hour} {
		if err := os.Chtimes(m.path("pid"), time.Time{}, time.Now().Add(-age)); err != nil {
			t.Fatal(err)
		}
		opens("the QEMU of another machine", false)
	}
}

func TestWatchTellsOnlyWhatChanged(t *testing.T) {
	useTempHome(t)
	newSite(t)
	cmd := exec.Command(vmProgram(t), "--json", "watch")
	in, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { cmd.Process.Kill() })
	lines := bufio.NewScanner(out)
	if !lines.Scan() || lines.Text() != "[]" {
		t.Fatalf("got %q", lines.Text())
	}
	time.Sleep(2 * time.Second)
	saved(t, "dev")
	var all []status
	if !lines.Scan() || json.Unmarshal(lines.Bytes(), &all) != nil || len(all) != 1 || all[0].Name != "dev" {
		t.Fatalf("got %q", lines.Text())
	}
	in.Close()
	if lines.Scan() {
		t.Errorf("got %q", lines.Text())
	}
	if err := cmd.Wait(); err != nil {
		t.Error(err)
	}
}
