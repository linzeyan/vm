//go:build linux

package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"sync"
	"time"

	"vm/interop"
)

const (
	fileTime   = 70 * time.Second // Windows remembers a file for a minute.
	maxFolders = 200
)

// watcher looks for changes in the files that Windows knows.
type watcher struct {
	lock  sync.Mutex
	files map[string]*watched
}

type watched struct {
	state  string
	used   time.Time
	listed bool
}

// watch lasts until the input ends.
func watch() {
	w := watcher{files: map[string]*watched{}}
	go func() {
		for now := range time.Tick(500 * time.Millisecond) {
			for _, name := range w.changes(now) {
				fmt.Println(strconv.Quote(name))
			}
		}
	}()
	for lines := bufio.NewScanner(os.Stdin); lines.Scan(); {
		var how, name string
		if _, err := fmt.Sscanf(lines.Text(), "%s %q", &how, &name); err == nil {
			w.use(how, name, time.Now())
		}
	}
}

func (w *watcher) use(how, name string, now time.Time) {
	w.lock.Lock()
	defer w.lock.Unlock()
	f := w.files[name]
	if f == nil || how == interop.Written {
		f = &watched{state: state(name), listed: f != nil && f.listed}
		w.files[name] = f
	}
	f.used = now
	if how == interop.Listed && !f.listed {
		f.listed = true
		w.forgetAFolder()
	}
}

func (w *watcher) forgetAFolder() {
	folders, oldest := 0, ""
	for name, f := range w.files {
		if f.listed {
			folders++
			if oldest == "" || f.used.Before(w.files[oldest].used) {
				oldest = name
			}
		}
	}
	if folders > maxFolders {
		delete(w.files, oldest)
	}
}

func (w *watcher) changes(now time.Time) []string {
	w.lock.Lock()
	defer w.lock.Unlock()
	var changed []string
	for name, f := range w.files {
		if s := state(name); s != f.state {
			f.state = s
			changed = append(changed, name)
		}
		if !f.listed && now.Sub(f.used) > fileTime {
			delete(w.files, name)
		}
	}
	return changed
}

func state(name string) string {
	info, err := os.Stat(name)
	if err != nil {
		return ""
	}
	return fmt.Sprint(info.Size(), info.ModTime().UnixNano())
}
