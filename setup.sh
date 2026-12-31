# Runs inside the machine after every start, as the login user. Quick when there is nothing left to do.
# The caller sets run to the path of vm-run and key to the one it logs in with, and sends that program.
exec 9>/tmp/vm-setup.lock && flock 9 || exit 1
if [ -x "$run" ]; then
  cat >/dev/null
else
  sudo sh -c 'rm -f /usr/local/lib/vm-run-*; cat >$0.part && chmod 755 $0.part' "$run" || exit 1
  # Logins do not need the SSH server of the system, but in an old machine this one went through it.
  sudo sh -c 'mkdir -p /etc/vm && cd /etc/vm || exit
    [ -e host_ed25519 ] || install -m 600 /etc/ssh/ssh_host_ed25519_key host_ed25519
    [ -e authorized_keys ] || echo "$1" >authorized_keys
    exec "$0" --install' "$run.part" "$key" || exit 1
fi
if ! [ -x /usr/bin/sshfs ]; then
  cloud-init status --wait >/dev/null || cloud-init status --long
  if [ -x /usr/bin/apt-get ]; then
    apt="sudo DEBIAN_FRONTEND=noninteractive apt-get -qq -o DPkg::Lock::Timeout=120 -o Acquire::Retries=3"
    $apt update && $apt install -y sshfs >/dev/null
  elif [ -x /usr/bin/dnf ]; then
    dnf="sudo dnf -qy --setopt=install_weak_deps=0 install"
    { [ -e /etc/fedora-release ] || $dnf epel-release; } >/dev/null && $dnf fuse-sshfs >/dev/null
  elif [ -x /usr/bin/zypper ]; then
    sudo zypper --non-interactive --quiet install --no-recommends sshfs >/dev/null
  elif [ -x /usr/bin/pacman ]; then
    pacman="sudo pacman --noconfirm --noprogressbar"
    sudo modprobe -a fuse binfmt_misc && $pacman -Sy --needed archlinux-keyring >/dev/null && $pacman -Su sshfs >/dev/null
  else
    sudo apk add -q sshfs && timeout 60 sh -c 'while [ -e /run/openrc/rc.starting ]; do sleep 0.2; done' &&
      { [ -e /etc/runlevels/default/sshd ] || sudo rc-service -q sshd stop; }
  fi || exit 1
fi
timeout 20 bash -c 'until mountpoint -q /mnt/c; do sleep 0.1; done' || { echo 'C:\ did not appear at /mnt/c'; exit 1; }

bin=/usr/local/bin
if ! [ -x "$run" ]; then
  sudo ln -sf "$run" $bin/wslpath
  system=/mnt/c/Windows/System32
  sudo ln -sf $system/cmd.exe $system/clip.exe $system/WindowsPowerShell/v1.0/powershell.exe /mnt/c/Windows/explorer.exe $bin
  sudo tee $bin/code >/dev/null <<'EOF'
#!/bin/sh
# Opens a folder or file of this machine in VS Code on Windows. Needs the Remote - SSH extension.
path=$(realpath -- "${1:-.}") || exit
cd / # cmd.exe would prefer a code.cmd in the current folder
case $path in
  *[\&\|\<\>^%\"]*) echo "code: cmd.exe cannot take the name $path" >&2; exit 1 ;;
  /mnt/c | /mnt/c/*) exec cmd.exe /c code "$path" ;;
esac
exec cmd.exe /c code --remote "ssh-remote+vm-$(uname -n)" "$path"
EOF
  sudo chmod 755 $bin/code
  sudo mv "$run.part" "$run" || exit 1
fi
misc=/proc/sys/fs/binfmt_misc
[ -e $misc/register ] || sudo sh -c "modprobe binfmt_misc; mount -t binfmt_misc binfmt_misc $misc"
entry=":vm-run:M::MZ::$run:F"
if [ "$(cat /etc/binfmt.d/vm-run.conf 2>/dev/null)" != "$entry" ]; then
  sudo mkdir -p /etc/binfmt.d
  echo "$entry" | sudo tee /etc/binfmt.d/vm-run.conf >/dev/null
  [ ! -e $misc/vm-run ] || echo -1 | sudo tee $misc/vm-run >/dev/null
fi
[ -e $misc/vm-run ] || echo "$entry" | sudo tee $misc/register >/dev/null
