# Runs inside the machine after every start, as the login user. Quick when there is nothing left to do.
# The caller sets run to the path of vm-run, and sends that program.
exec 9>/tmp/vm-setup.lock && flock 9 || exit 1
if [ -x "$run" ]; then
  cat >/dev/null
else
  sudo sh -c 'rm -f /usr/local/lib/vm-run-*; cat >$0.part && chmod 755 $0.part' "$run" || exit 1
fi
if ! [ -x /usr/bin/sshfs ]; then
  cloud-init status --wait >/dev/null || cloud-init status --long
  apt="sudo DEBIAN_FRONTEND=noninteractive apt-get -qq -o DPkg::Lock::Timeout=120 -o Acquire::Retries=3"
  $apt update && $apt install -y sshfs >/dev/null || exit 1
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
exec cmd.exe /c code --remote "ssh-remote+vm-$(hostname)" "$path"
EOF
  sudo chmod 755 $bin/code
  sudo mv "$run.part" "$run" || exit 1
fi
[ -e /proc/sys/fs/binfmt_misc/vm-run ] || echo ":vm-run:M::MZ::$run:F" | sudo tee /proc/sys/fs/binfmt_misc/register >/dev/null
