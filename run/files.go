//go:build linux

package main

import (
	"bytes"
	"cmp"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"
	"syscall"
	"unicode/utf8"

	"vm/interop"
)

// showFiles prints what is at a path of the files that a process sees, as JSON. It runs as root.
func showFiles(process, path string) error {
	root := filepath.Join("/proc", process, "root")
	if err := errors.Join(syscall.Chroot(root), os.Chdir("/")); err != nil {
		return err
	}
	seen, err := lookAt(filepath.Join("/", path))
	if err != nil {
		return err
	}
	return writeFiles(os.Stdout, seen)
}

func writeFiles(to io.Writer, seen interop.Files) error {
	return json.MarshalWrite(to, seen, jsontext.AllowInvalidUTF8(true)) // A name can be any bytes.
}

func lookAt(path string) (interop.Files, error) {
	seen := interop.Files{Path: path}
	info, err := os.Stat(path)
	if err != nil {
		return seen, err
	}
	switch {
	case info.IsDir():
		seen.Folder = true
		seen.Entries, err = entries(path)
	case info.Mode().IsRegular():
		seen.Bytes = info.Size()
		seen.Text, err = textOf(path)
	default:
		return seen, errors.New("this is neither a file nor a folder")
	}
	return seen, err
}

func entries(folder string) ([]interop.File, error) {
	inside, err := os.ReadDir(folder)
	if err != nil {
		return nil, err
	}
	all := make([]interop.File, 0, len(inside))
	for _, entry := range inside {
		info, err := entry.Info()
		if err != nil {
			continue // It is gone.
		}
		f := interop.File{Name: entry.Name(), Bytes: info.Size(), Changed: info.ModTime().Unix()}
		if info.Mode()&os.ModeSymlink != 0 {
			path := filepath.Join(folder, f.Name)
			f.To, _ = os.Readlink(path)
			if info, err = os.Stat(path); err != nil {
				f.Kind = interop.Neither
				all = append(all, f)
				continue
			}
			f.Bytes = info.Size()
		}
		switch {
		case info.IsDir():
			f.Kind = interop.AFolder
		case info.Mode().IsRegular():
			f.Kind = interop.AFile
		default:
			f.Kind = interop.Neither
		}
		all = append(all, f)
	}
	slices.SortFunc(all, func(a, b interop.File) int {
		folder := func(f interop.File) int {
			if f.Kind == interop.AFolder {
				return 0
			}
			return 1
		}
		return cmp.Or(cmp.Compare(folder(a), folder(b)), cmp.Compare(a.Name, b.Name))
	})
	return all, nil
}

// textOf returns nothing if the file has something else than text.
func textOf(path string) (*string, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	b, err := io.ReadAll(io.LimitReader(f, interop.MostText+1))
	if err != nil {
		return nil, err
	}
	if len(b) > interop.MostText {
		b = b[:interop.MostText]
		for range utf8.UTFMax - 1 { // The end may be a part of a character.
			if r, size := utf8.DecodeLastRune(b); r != utf8.RuneError || size != 1 {
				break
			}
			b = b[:len(b)-1]
		}
	}
	if bytes.IndexByte(b, 0) >= 0 || !utf8.Valid(b) {
		return nil, nil
	}
	return new(string(b)), nil
}
