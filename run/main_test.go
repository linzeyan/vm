//go:build linux

package main

import (
	"slices"
	"testing"
)

// Scripts that worked in WSL must hand the same variables to Windows programs here.
func TestWindowsGetsTheVariablesThatWSLENVLists(t *testing.T) {
	for name, value := range map[string]string{
		"TEXT": "/mnt/c/a", "FOLDER": "/mnt/c/Users/a b", "HERE": "/home/dev", "FOLDERS": "/mnt/c/a:/home:b", "EMPTY": "",
	} {
		t.Setenv(name, value)
	}
	for list, want := range map[string][]string{
		"":                       nil,
		"TEXT":                   {"TEXT=/mnt/c/a"},
		":TEXT/w::NOT_SET:EMPTY": {"TEXT=/mnt/c/a"},
		"TEXT/u:TEXT/uw:TEXT/x":  nil,
		"FOLDER/p:HERE/wp":       {`FOLDER=C:\Users\a b`, `HERE=V:\home\dev`},
		"FOLDERS/l":              {`FOLDERS=C:\a;V:\home;b`},
		"FOLDERS/p:TEXT":         {`FOLDERS=C:\a;V:\home;b`, "TEXT=/mnt/c/a"},
	} {
		if got := windowsEnv(list, "V:"); !slices.Equal(got, want) {
			t.Errorf("%q: got %q, want %q", list, got, want)
		}
	}
	if got := windowsEnv("HERE/p", ""); !slices.Equal(got, []string{"HERE=/home/dev"}) {
		t.Errorf("without a drive: %q", got)
	}
}
