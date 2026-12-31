# Runs inside the machine as root: "on USER" installs Docker if it is not there and starts it, "off" stops it.
set -e
exec 9>/run/vm-docker.lock
flock 9
if [ "$1" = off ]; then
  systemctl disable --now docker.socket docker.service containerd.service
  exit
fi
unfinished=/var/lib/vm-docker-unfinished
if ! [ -x /usr/bin/dockerd ] || [ -e $unfinished ]; then
  touch $unfinished
  . /etc/os-release
  from=https://download.docker.com/linux/$ID
  install -d /etc/apt/keyrings
  curl -fsS --retry 3 -o /etc/apt/keyrings/docker.asc "$from/gpg"
  cat >/etc/apt/sources.list.d/docker.sources <<END
Types: deb
URIs: $from
Suites: $VERSION_CODENAME
Components: stable
Architectures: $(dpkg --print-architecture)
Signed-By: /etc/apt/keyrings/docker.asc
END
  exec 8>/var/lib/apt/daily_lock
  flock 8
  export DEBIAN_FRONTEND=noninteractive
  apt="apt-get -q -o DPkg::Lock::Timeout=600 -o Acquire::Retries=3"
  dpkg --configure -a || true
  $apt update
  $apt -o APT::Status-Fd=1 install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
  rm $unfinished
fi
usermod -aG docker "$2"
systemctl enable --now docker.service
