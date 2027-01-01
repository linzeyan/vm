# Installs $0 as the service that lets vm.exe into the machine. Runs as root.
set -e
program=/usr/local/sbin/vm-login
mkdir -p /usr/local/sbin
cp "$0" $program.part
chmod 755 $program.part

mkdir -p /etc/vm
cat >/etc/vm/sshd_config <<'END'
# Written by vm.exe, only for its own logins. The SSH server of the system does not read it.
HostKey /etc/vm/host_ed25519
AuthorizedKeysFile /etc/vm/authorized_keys
PasswordAuthentication no
KbdInteractiveAuthentication no
AcceptEnv LANG LC_*
X11Forwarding yes
Subsystem sftp internal-sftp
END
if [ -e /etc/pam.d/sshd ]; then
  printf 'UsePAM yes\nPrintMotd no\n' >>/etc/vm/sshd_config
fi

mkdir -p /etc/udev/rules.d
cat >/etc/udev/rules.d/80-vm.rules <<'END'
SUBSYSTEM=="net", ATTR{address}=="52:54:00:76:6d:*", ENV{NM_UNMANAGED}="1", ENV{VM_LAN}="1"
END

if [ -d /run/systemd/system ]; then
  mkdir -p /etc/systemd/network
  printf '[Match]\nProperty=VM_LAN=1\n\n[Link]\nUnmanaged=yes\n' >/etc/systemd/network/00-vm.network
  ! systemctl -q is-active systemd-networkd || systemctl --no-block reload systemd-networkd
  units=vm-login.service
  if [ -e /sys/fs/selinux/enforce ]; then
    restorecon $program.part
    units="vm-login.socket $units"
    cat >/etc/systemd/system/vm-login.socket <<END
[Socket]
ListenStream=/run/vm-login.sock
SocketMode=0600
Accept=yes
MaxConnections=1000

[Install]
WantedBy=sockets.target
END
    cat >/etc/systemd/system/vm-login@.service <<END
[Unit]
Description=A login of vm.exe
CollectMode=inactive-or-failed

[Service]
ExecStart=-/usr/sbin/sshd -i -f /etc/vm/sshd_config
StandardInput=socket
KillMode=process
END
  fi
  cat >/etc/systemd/system/vm-login.service <<END
[Unit]
Description=Logins of vm.exe
After=systemd-user-sessions.service vm-login.socket
StartLimitIntervalSec=0

[Service]
ExecStart=$program
Restart=always
RestartSec=1
KillMode=process

[Install]
WantedBy=multi-user.target
END
  sync
  mv $program.part $program
  systemctl daemon-reload
  systemctl --no-block enable --now $units
else
  cat >/etc/init.d/vm-login <<END
#!/sbin/openrc-run
description="Logins of vm.exe"
supervisor=supervise-daemon
command=$program
respawn_delay=1
respawn_max=0
END
  chmod 755 /etc/init.d/vm-login
  sync
  mv $program.part $program
  rc-update -q add vm-login default
  rc-service -q vm-login start
fi
