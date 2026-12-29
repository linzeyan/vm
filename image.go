package main

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"

	"golang.org/x/term"
)

const (
	imageBase = "https://cloud-images.ubuntu.com/minimal/releases/noble/release/"
	imageName = "ubuntu-24.04-minimal-cloudimg-amd64.img"
)

func ubuntuImage(base string) (string, error) {
	path := filepath.Join(cacheDir(), imageName)
	if _, err := os.Stat(path); err == nil {
		return path, nil
	}
	if err := os.MkdirAll(cacheDir(), 0o700); err != nil {
		return "", err
	}
	unlock, err := lockFile(path+".lock", 30*time.Minute)
	if err != nil {
		return "", err
	}
	defer unlock()
	if _, err := os.Stat(path); err == nil {
		return path, nil
	}

	want, err := publishedSum(base)
	if err != nil {
		return "", err
	}
	part := path + ".part"
	f, err := os.Create(part)
	if err != nil {
		return "", err
	}
	h := sha256.New()
	err = download("ubuntu", "Ubuntu 24.04", base+imageName, io.MultiWriter(f, h))
	if err := errors.Join(err, f.Close()); err != nil {
		return "", err
	}
	if got := hex.EncodeToString(h.Sum(nil)); got != want {
		os.Remove(part)
		return "", fmt.Errorf("%s is damaged: its SHA-256 is %s, Ubuntu published %s", imageName, got, want)
	}
	return path, retry(func() error { return os.Rename(part, path) })
}

func publishedSum(base string) (string, error) {
	r, err := get(base + "SHA256SUMS")
	if err != nil {
		return "", err
	}
	defer r.Body.Close()
	lines := bufio.NewScanner(r.Body)
	for lines.Scan() {
		if sum, ok := strings.CutSuffix(lines.Text(), " *"+imageName); ok {
			return sum, nil
		}
	}
	if err := lines.Err(); err != nil {
		return "", err
	}
	return "", fmt.Errorf("%sSHA256SUMS does not list %s", base, imageName)
}

func get(url string) (*http.Response, error) {
	r, err := http.Get(url)
	if err != nil {
		return nil, err
	}
	if r.StatusCode != http.StatusOK {
		r.Body.Close()
		return nil, fmt.Errorf("%s: %s", url, r.Status)
	}
	return r, nil
}

// download tells people what it is, and programs its code.
func download(code, what, url string, to io.Writer) error {
	r, err := get(url)
	if err != nil {
		return err
	}
	defer r.Body.Close()
	p := &progress{code: code, total: r.ContentLength, live: asJSON || term.IsTerminal(int(os.Stderr.Fd()))}
	notice{Event: "downloading", Code: code, Text: fmt.Sprintf("downloading %s, %d MB", what, p.total>>20)}.tell()
	if _, err := io.Copy(io.MultiWriter(to, p), r.Body); err != nil {
		return fmt.Errorf("downloading %s: %w", url, err)
	}
	return nil
}

func fetch(code, what, url string) ([]byte, error) {
	var b bytes.Buffer
	if err := download(code, what, url, &b); err != nil {
		return nil, err
	}
	return b.Bytes(), nil
}

type progress struct {
	code        string
	done, total int64
	live        bool
	next        int64 // the percentage to show next
}

func (p *progress) Write(b []byte) (int, error) {
	p.done += int64(len(b))
	if !p.live || p.total <= 0 || p.done*100/p.total < p.next {
		return len(b), nil
	}
	percent := p.done * 100 / p.total
	p.next = percent + 1
	if asJSON {
		notice{Event: "downloading", Code: p.code, Percent: &percent}.send()
		return len(b), nil
	}
	fmt.Fprintf(os.Stderr, "\r%3d%%", percent)
	if p.done == p.total {
		fmt.Fprintln(os.Stderr)
	}
	return len(b), nil
}
