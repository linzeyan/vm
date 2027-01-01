//go:build linux

package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"vm/interop"
)

func TestFilesOfAFolder(t *testing.T) {
	folder := t.TempDir()
	at := func(name string) string { return filepath.Join(folder, name) }
	os.Mkdir(at("z folder"), 0o700)
	os.WriteFile(at("a\nb"), []byte("12345"), 0o600)
	os.Symlink("z folder", at("to folder"))
	os.Symlink("nowhere", at("to nothing"))
	seen, err := lookAt(folder)
	if err != nil || !seen.Folder || seen.Text != nil {
		t.Fatal(seen, err)
	}
	var got []string
	for _, f := range seen.Entries {
		if f.Changed == 0 {
			t.Errorf("%q has no time", f.Name)
		}
		got = append(got, strings.Join([]string{f.Name, f.Kind, f.To}, "|"))
	}
	want := []string{"to folder|folder|z folder", "z folder|folder|", "a\nb|file|", "to nothing|other|nowhere"}
	if strings.Join(got, ";") != strings.Join(want, ";") {
		t.Errorf("got %q", got)
	}
	if seen.Entries[2].Bytes != 5 {
		t.Errorf("got %+v", seen.Entries[2])
	}
	if _, err := lookAt(at("gone")); err == nil {
		t.Error("what is not there is no error")
	}
}

func TestANameThatIsNoTextDoesNotHideTheOthers(t *testing.T) {
	var out bytes.Buffer
	if err := writeFiles(&out, interop.Files{Path: "/", Folder: true, Entries: []interop.File{{Name: "caf\xe9"}, {Name: "web"}}}); err != nil {
		t.Fatal(err)
	}
	if got := out.String(); !strings.Contains(got, "caf\ufffd") || !strings.Contains(got, `"web"`) {
		t.Errorf("got %s", got)
	}
}

func TestOnlyTextIsShown(t *testing.T) {
	path := filepath.Join(t.TempDir(), "file")
	long := strings.Repeat("中", interop.MostText/3+10)
	for content, want := range map[string]*string{
		"":            new(""),
		"中文\n":        new("中文\n"),
		"\x7fELF\x00": nil,
		"\xff\xfeab":  nil,
		long:          new(long[:interop.MostText/3*3]),
	} {
		if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
		seen, err := lookAt(path)
		if err != nil || seen.Bytes != int64(len(content)) || seen.Folder {
			t.Errorf("got %v and %d bytes", err, seen.Bytes)
		}
		if (seen.Text == nil) != (want == nil) || want != nil && *seen.Text != *want {
			t.Errorf("the text of %.10q is wrong", content)
		}
	}
}
