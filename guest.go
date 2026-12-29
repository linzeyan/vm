package main

import (
	"crypto/ed25519"
	"encoding/json/v2"
	"encoding/pem"
	"net"
	"os"
	"strconv"
	"time"

	"golang.org/x/crypto/ssh"
)

const (
	guestUserID = 1000
	loginKey    = "id_ed25519"
	hostKey     = "host_ed25519.pub"
)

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
			"name":                m.User,
			"shell":               "/bin/bash",
			"sudo":                "ALL=(ALL) NOPASSWD:ALL",
			"ssh_authorized_keys": []string{loginPublic},
			"lock_passwd":         false,
			"passwd":              "*",
		}},
		"ssh_keys": map[string]string{"ed25519_private": hostPrivate, "ed25519_public": hostPublic},
		"bootcmd":  []string{first},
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

func (m *Machine) dial() (*ssh.Client, error) {
	private, err := os.ReadFile(m.path(loginKey))
	if err != nil {
		return nil, err
	}
	signer, err := ssh.ParsePrivateKey(private)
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

	addr := net.JoinHostPort("127.0.0.1", strconv.Itoa(m.SSHPort))
	c, err := net.DialTimeout("tcp", addr, 5*time.Second)
	if err != nil {
		return nil, err
	}
	c.SetDeadline(time.Now().Add(5 * time.Second))
	conn, channels, requests, err := ssh.NewClientConn(c, addr, &ssh.ClientConfig{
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
