# Runs inside the machine as root: "on USER" installs Docker if it is not there and starts it, "off" stops it.
set -e
exec 9>/run/vm-docker.lock
flock 9
if [ "$1" = off ]; then
  if [ -d /run/systemd/system ]; then
    systemctl disable --now docker.socket docker.service containerd.service
  else
    rc-update -q del docker default || true
    rc-service -q docker stop
  fi
  exit
fi
restart_first() {
  echo "The kernel was updated: restart the machine, then try again"
  exit 1
}
unfinished=/var/lib/vm-docker-unfinished
if ! [ -x /usr/bin/dockerd ] || [ -e $unfinished ]; then
  touch $unfinished
  . /etc/os-release
  from=https://download.docker.com/linux
  official="docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin"
  case $ID in
  ubuntu | debian)
    install -d /etc/apt/keyrings
    curl -fsS --retry 3 -o /etc/apt/keyrings/docker.asc "$from/$ID/gpg"
    cat >/etc/apt/sources.list.d/docker.sources <<END
Types: deb
URIs: $from/$ID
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
    $apt -o APT::Status-Fd=1 install -y $official
    ;;
  fedora | rocky | almalinux)
    if [ "$ID" != fedora ]; then
      ID=rhel
      official="$official iptables-nft"
      dnf -y install "kernel-modules-extra-$(uname -r)" || dnf -y install kernel-modules-extra
      modprobe xt_addrtype || restart_first
    fi
    curl -fsS --retry 3 -o /etc/yum.repos.d/docker-ce.repo "$from/$ID/docker-ce.repo"
    watched docker "/var/cache/dnf /var/cache/libdnf5" dnf -y --setopt=install_weak_deps=0 install $official
    ;;
  opensuse*)
    export ZYPP_LOCK_TIMEOUT=600
    watched docker "/var/cache/zypp/packages /var/adm/mount" \
      zypper --non-interactive install --no-recommends docker docker-buildx docker-compose
    systemctl mask docker.socket
    ;;
  arch)
    [ -d "/lib/modules/$(uname -r)" ] || restart_first
    pgrep -x pacman >/dev/null || rm -f /var/lib/pacman/db.lck
    watched docker /var/cache/pacman/pkg pacman -Sy --needed --noconfirm --noprogressbar docker docker-buildx docker-compose
    ;;
  alpine)
    watched docker "" apk --wait 600 --progress-fd 1 add docker docker-cli-buildx docker-cli-compose
    ;;
  *)
    echo "vm cannot install Docker in $ID"
    exit 1
    ;;
  esac
  rm $unfinished
fi
if [ -d /run/systemd/system ]; then
  usermod -aG docker "$2"
  systemctl enable --now docker.service
else
  addgroup "$2" docker
  rc-update -q add docker default
  rc-service -q docker start 9>&-
  for _ in $(seq 300); do
    ! docker version >/dev/null 2>&1 || exit 0
    sleep 1
  done
  echo "Docker does not answer"
  exit 1
fi
