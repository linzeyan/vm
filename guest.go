package main

import (
	"context"
	"crypto/ed25519"
	"encoding/json/v2"
	"encoding/pem"
	"fmt"
	"io"
	"net"
	"os"
	"strconv"
	"time"

	"golang.org/x/crypto/ssh"

	"vm/interop"
)

const (
	guestUserID = 1000
	loginKey    = "id_ed25519"
	hostKey     = "host_ed25519.pub"
)

// answerUs runs at every start before there is a user, and does its work the first time: the machine answers us from then
// on, and the SSH server of the system is off.
const answerUs = `[ -e /usr/local/sbin/vm-login ] || {
	for unit in ssh.socket ssh.service sshd.service; do systemctl --no-block disable --now $unit; done
	rc-update del sshd
	mkdir -p /run/vm-seed
	mount -o ro LABEL=cidata /run/vm-seed && /run/vm-seed/vm-run ` + interop.Install + `
	umount /run/vm-seed
}`

// writeSeed makes the SSH keys and the folder cloud-init reads on the first boot.
func (m *Machine) writeSeed(first string) error {
	loginPrivate, loginPublic, err := newKey()
	if err != nil {
		return err
	}
	hostPrivate, hostPublic, err := newKey()
	if err != nil {
		return err
	}
	user, err := json.Marshal(map[string]any{
		"users": []any{map[string]any{
			"name":        m.User,
			"shell":       "/bin/bash",
			"sudo":        "ALL=(ALL) NOPASSWD:ALL",
			"lock_passwd": false,
			"passwd":      "*",
		}},
		"write_files": []any{
			map[string]string{"path": "/etc/vm/host_ed25519", "content": hostPrivate, "permissions": "0600"},
			map[string]string{"path": "/etc/vm/authorized_keys", "content": loginPublic},
		},
		"ssh_genkeytypes": []string{"ed25519"},
		"bootcmd":         []string{first, answerUs},
	})
	if err != nil {
		return err
	}
	meta, err := json.Marshal(map[string]string{"instance-id": m.Name, "local-hostname": m.Name})
	if err != nil {
		return err
	}
	if err := os.MkdirAll(m.path("seed"), 0o700); err != nil {
		return err
	}
	for name, content := range map[string]string{
		loginKey:         loginPrivate,
		hostKey:          hostPublic,
		"seed/user-data": "#cloud-config\n" + string(user) + "\n",
		"seed/meta-data": string(meta) + "\n",
		"seed/vm-run":    string(vmRun),
	} {
		if err := os.WriteFile(m.path(name), []byte(content), 0o600); err != nil {
			return err
		}
	}
	return nil
}

func newKey() (private, public string, err error) {
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		return "", "", err
	}
	block, err := ssh.MarshalPrivateKey(priv, "")
	if err != nil {
		return "", "", err
	}
	sshPub, err := ssh.NewPublicKey(pub)
	if err != nil {
		return "", "", err
	}
	return string(pem.EncodeToMemory(block)), string(ssh.MarshalAuthorizedKey(sshPub)), nil
}

// signer has the key that we log in with.
func (m *Machine) signer() (ssh.Signer, error) {
	private, err := os.ReadFile(m.path(loginKey))
	if err != nil {
		return nil, err
	}
	return ssh.ParsePrivateKey(private)
}

// reach returns a connection to an SSH server in the machine that only we use.
func (m *Machine) reach(ctx context.Context) (net.Conn, error) {
	if m.SSHPort != 0 {
		d := net.Dialer{Timeout: 5 * time.Second}
		return d.DialContext(ctx, "tcp", net.JoinHostPort("127.0.0.1", strconv.Itoa(m.SSHPort)))
	}
	return m.call(ctx)
}

// call tells the machine a port that is open only for this, and the machine connects to it. While it starts it takes a while.
func (m *Machine) call(ctx context.Context) (net.Conn, error) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	defer l.Close()
	line, err := m.dialQEMU(ctx, sshSocket)
	if err != nil {
		return nil, err
	}
	defer line.Close()
	if _, err := fmt.Fprintln(line, l.Addr().(*net.TCPAddr).Port); err != nil {
		return nil, err
	}
	go func() {
		io.Copy(io.Discard, line) // ends when QEMU does
		l.Close()
	}()
	defer context.AfterFunc(ctx, func() { l.Close() })()
	l.(*net.TCPListener).SetDeadline(time.Now().Add(30 * time.Second))
	return l.Accept()
}

func (m *Machine) dial(ctx context.Context) (*ssh.Client, error) {
	signer, err := m.signer()
	if err != nil {
		return nil, err
	}
	public, err := os.ReadFile(m.path(hostKey))
	if err != nil {
		return nil, err
	}
	host, _, _, _, err := ssh.ParseAuthorizedKey(public)
	if err != nil {
		return nil, err
	}

	c, err := m.reach(ctx)
	if err != nil {
		return nil, err
	}
	c.SetDeadline(time.Now().Add(5 * time.Second))
	conn, channels, requests, err := ssh.NewClientConn(c, m.Name, &ssh.ClientConfig{
		User:              m.User,
		Auth:              []ssh.AuthMethod{ssh.PublicKeys(signer)},
		HostKeyCallback:   ssh.FixedHostKey(host),
		HostKeyAlgorithms: []string{ssh.KeyAlgoED25519},
	})
	if err != nil {
		c.Close()
		return nil, err
	}
	c.SetDeadline(time.Time{})
	return ssh.NewClient(conn, channels, requests), nil
}
