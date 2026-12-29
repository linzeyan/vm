package main

import (
	"os"
	"path/filepath"
)

// Everything is kept where the XDG Base Directory Specification says, on Windows as well.
func configDir() string { return baseDir("XDG_CONFIG_HOME", ".config") }
func dataDir() string   { return baseDir("XDG_DATA_HOME", ".local/share") }
func cacheDir() string  { return baseDir("XDG_CACHE_HOME", ".cache") }

func baseDir(variable, usual string) string {
	base := os.Getenv(variable)
	if !filepath.IsAbs(base) { // The specification says to ignore these.
		user, err := os.UserHomeDir()
		if err != nil {
			panic(err)
		}
		base = filepath.Join(user, usual)
	}
	return filepath.Join(base, "vm")
}
