package main

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"crypto/sha512"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"golang.org/x/term"
)

// system is a Linux that a machine can have.
type system struct {
	name, title, image string
	sums               string // a list with the SHA-256 or SHA-512 of the image
	first              string // runs at every start before there is a user
}

const defaultSystem = "ubuntu"

var systems = []system{
	{
		name: defaultSystem, title: "Ubuntu 24.04",
		image: "https://cloud-images.ubuntu.com/minimal/releases/noble/release/ubuntu-24.04-minimal-cloudimg-amd64.img",
		sums:  "https://cloud-images.ubuntu.com/minimal/releases/noble/release/SHA256SUMS",
	},
	{
		name: "ubuntu26", title: "Ubuntu 26.04",
		image: "https://cloud-images.ubuntu.com/minimal/releases/resolute/release/ubuntu-26.04-minimal-cloudimg-amd64.img",
		sums:  "https://cloud-images.ubuntu.com/minimal/releases/resolute/release/SHA256SUMS",
	},
	{
		name: "debian", title: "Debian 13",
		image: "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2",
		sums:  "https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS",
	},
	{
		name: "fedora", title: "Fedora 45",
		image: "https://download.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-45-1.4.x86_64.qcow2",
		sums:  "https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/Fedora-Cloud-45-1.4-x86_64-CHECKSUM",
	},
	{
		name: "arch", title: "Arch Linux",
		image: "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2",
		sums:  "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2.SHA256",
		first: "systemctl --no-block disable --now systemd-time-wait-sync",
	},
	{
		name: "alpine", title: "Alpine 3.24",
		image: "https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/cloud/generic_alpine-3.24.1-x86_64-bios-cloudinit-r0.qcow2",
		sums:  "https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/cloud/generic_alpine-3.24.1-x86_64-bios-cloudinit-r0.qcow2.sha512",
		first: `[ -x /bin/bash ] || {
			deluser --remove-home alpine
			apk add -q bash sudo
			echo AllowTcpForwarding yes >/etc/ssh/sshd_config.d/vm.conf
			sed -i s/^timeout=.*/timeout=1/ /etc/update-extlinux.conf && update-extlinux
		}`,
	},
	{
		name: "rocky", title: "Rocky Linux 10",
		image: "https://dl.rockylinux.org/pub/rocky/10/images/x86_64/Rocky-10-GenericCloud-Base.latest.x86_64.qcow2",
		sums:  "https://dl.rockylinux.org/pub/rocky/10/images/x86_64/Rocky-10-GenericCloud-Base.latest.x86_64.qcow2.CHECKSUM",
	},
	{
		name: "alma", title: "AlmaLinux 10",
		image: "https://repo.almalinux.org/almalinux/10/cloud/x86_64/images/AlmaLinux-10-GenericCloud-latest.x86_64.qcow2",
		sums:  "https://repo.almalinux.org/almalinux/10/cloud/x86_64/images/CHECKSUM",
	},
	{
		name: "opensuse", title: "openSUSE Leap 16.1",
		image: "https://download.opensuse.org/distribution/leap/16.1/appliances/Leap-16.1-Minimal-VM.x86_64-Cloud.qcow2",
		sums:  "https://download.opensuse.org/distribution/leap/16.1/appliances/Leap-16.1-Minimal-VM.x86_64-Cloud.qcow2.sha256",
	},
}

func findSystem(name string) (system, error) {
	i := slices.IndexFunc(systems, func(s system) bool { return s.name == name })
	if i < 0 {
		names := make([]string, len(systems))
		for i, s := range systems {
			names[i] = s.name
		}
		return system{}, fmt.Errorf("there is no system called %q, only %s", name, strings.Join(names, ", "))
	}
	return systems[i], nil
}

func (s system) download() (string, error) {
	name := path.Base(s.image)
	path := filepath.Join(cacheDir(), name)
	if err := private(cacheDir(), true); err != nil {
		return "", err
	}
	if _, err := os.Stat(path); err == nil {
		return path, nil
	}
	unlock, err := lockFile(path+".lock", 30*time.Minute)
	if err != nil {
		return "", err
	}
	defer unlock()
	if _, err := os.Stat(path); err == nil {
		return path, nil
	}

	want, err := s.publishedSum()
	if err != nil {
		return "", err
	}
	part := path + ".part"
	f, err := os.Create(part)
	if err != nil {
		return "", err
	}
	h := sha256.New()
	if len(want) == hex.EncodedLen(sha512.Size) {
		h = sha512.New()
	}
	err = download(s.name, s.title, s.image, io.MultiWriter(f, h))
	if err := errors.Join(err, f.Close()); err != nil {
		return "", err
	}
	if got := hex.EncodeToString(h.Sum(nil)); got != want {
		os.Remove(part)
		return "", fmt.Errorf("%s is damaged: its checksum is %s, %s has %s", name, got, s.sums, want)
	}
	return path, retry(func() error { return os.Rename(part, path) })
}

// publishedSum understands "SUM  NAME", "SUM *NAME", "SHA256 (NAME) = SUM" and a list that is only one SUM.
func (s system) publishedSum() (string, error) {
	r, err := get(onlyHTTPS, s.sums)
	if err != nil {
		return "", err
	}
	defer r.Body.Close()
	lines := bufio.NewScanner(r.Body)
	for lines.Scan() {
		words := strings.FieldsFunc(lines.Text(), func(c rune) bool { return strings.ContainsRune(" *()=", c) })
		if len(words) != 1 && !slices.Contains(words, path.Base(s.image)) {
			continue
		}
		for _, word := range words {
			if sum, err := hex.DecodeString(word); err == nil && (len(sum) == sha256.Size || len(sum) == sha512.Size) {
				return word, nil
			}
		}
	}
	if err := lines.Err(); err != nil {
		return "", err
	}
	return "", fmt.Errorf("%s does not list %s", s.sums, path.Base(s.image))
}

// onlyHTTPS does not go on to http from there. It is for the files that say which others are genuine.
var onlyHTTPS = &http.Client{CheckRedirect: func(next *http.Request, before []*http.Request) error {
	if before[len(before)-1].URL.Scheme == "https" && next.URL.Scheme != "https" {
		return fmt.Errorf("it leads to %s, which is not https", next.URL)
	}
	if len(before) >= 10 {
		return errors.New("it leads from one address to the next without end")
	}
	return nil
}}

func get(client *http.Client, url string) (*http.Response, error) {
	r, err := client.Get(url)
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
	r, err := get(http.DefaultClient, url)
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
