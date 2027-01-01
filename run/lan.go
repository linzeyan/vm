//go:build linux

package main

import (
	"errors"
	"fmt"
	"net"
	"os/exec"
	"strconv"
	"strings"

	"golang.org/x/sys/unix"

	"vm/interop"
)

// joinLAN gives the network cards that lead to other machines their addresses, and prints their names. It runs as root.
func joinLAN() error {
	cards, err := net.Interfaces()
	if err != nil {
		return err
	}
	var problems []error
	for _, card := range cards {
		if number, ok := strings.CutPrefix(card.HardwareAddr.String(), interop.LANCard); ok {
			n, err := strconv.ParseUint(number, 16, 8)
			if err != nil {
				problems = append(problems, err)
				continue
			}
			name, err := finalName(card.Index)
			if err == nil {
				err = setAddress(name, net.ParseIP(interop.LANAddress+strconv.FormatUint(n, 10)))
				fmt.Println(name)
			}
			problems = append(problems, err)
		}
	}
	return errors.Join(problems...)
}

// finalName is what the card is called once udev, where there is one, has renamed it.
func finalName(index int) (string, error) {
	if settle, err := exec.LookPath("udevadm"); err == nil {
		exec.Command(settle, "settle", "--timeout=30").Run()
	}
	card, err := net.InterfaceByIndex(index)
	if err != nil {
		return "", err
	}
	return card.Name, nil
}

func setAddress(card string, address net.IP) error {
	fd, err := unix.Socket(unix.AF_INET, unix.SOCK_DGRAM|unix.SOCK_CLOEXEC, 0)
	if err != nil {
		return err
	}
	defer unix.Close(fd)
	is, err := unix.NewIfreq(card)
	if err != nil {
		return err
	}
	for _, set := range []struct {
		request uint
		ip      net.IP
	}{{unix.SIOCSIFADDR, address}, {unix.SIOCSIFNETMASK, net.IPv4(255, 255, 255, 0)}} {
		if err := is.SetInet4Addr(set.ip.To4()); err != nil {
			return err
		}
		if err := unix.IoctlIfreq(fd, set.request, is); err != nil {
			return err
		}
	}
	is.SetUint16(unix.IFF_UP | unix.IFF_RUNNING)
	return unix.IoctlIfreq(fd, unix.SIOCSIFFLAGS, is)
}
