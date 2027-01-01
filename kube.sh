# Runs inside the machine as root. "on USER" installs k3s if it is not there and starts it, "off" stops it with all that runs
# in it, "remove" deletes it. The caller sets role to server or agent, config to its settings, and
# patience to the seconds that k3s has to start.
set -e
PATH=$PATH:/usr/local/bin
exec 9>/run/vm-kube.lock
flock 9
bin=/usr/local/bin/k3s
service=k3s
[ "$role" = server ] || service=k3s-agent
quietly() {
  "$@" >/run/vm-kube.log 2>&1 || {
    cat /run/vm-kube.log
    return 1
  }
}
case $1 in
off)
  if [ -d /run/systemd/system ]; then
    systemctl disable --now $service
  else
    rc-update -q del $service default || true
    rc-service -q $service stop
  fi
  quietly k3s-killall.sh
  [ ! -x /usr/bin/docker ] || docker ps -aq --filter label=io.kubernetes.pod.uid | xargs -r docker rm -f >/dev/null
  exit
  ;;
remove)
  for service in k3s k3s-agent; do
    [ ! -x /usr/local/bin/$service-uninstall.sh ] || quietly $service-uninstall.sh
  done
  rm -rf /etc/rancher /var/lib/rancher
  exit
  ;;
esac

fetch() { # URL, file
  size=$(curl -fsSLI --retry 3 "$1" | tr -d '\r' | awk 'tolower($1) == "content-length:" {n = $2} END {print n + 0}')
  curl -fsSL --retry 3 -o "$2" "$1" &
  while kill -0 $! 2>/dev/null; do
    [ "$size" = 0 ] || [ ! -e "$2" ] || echo "dlstatus:k3s:$(($(stat -c %s "$2") * 100 / size))"
    sleep 1
  done
  wait $!
}

mkdir -p /etc/rancher/k3s/config.yaml.d
(umask 077 && echo "$config" >/etc/rancher/k3s/config.yaml.d/vm.yaml)
[ "$role" = agent ] || chmod 644 /etc/rancher/k3s/config.yaml.d/vm.yaml
[ -x /usr/bin/curl ] || apk --wait 600 add curl
if ! [ -x $bin ]; then
  mkdir -p /usr/local/bin
  if [ -s $bin.new ]; then
    mv $bin.new $bin.part
  else
    version=$(curl -fsS --retry 3 -o /dev/null -w '%{redirect_url}' https://update.k3s.io/v1-release/channels/stable)
    from=https://github.com/k3s-io/k3s/releases/download/${version##*/}
    echo "Downloading $from/k3s"
    sum=$(curl -fsSL --retry 3 "$from/sha256sum-amd64.txt" | awk '$2 == "k3s" {print $1}')
    fetch "$from/k3s" $bin.part
    echo "$sum  $bin.part" | sha256sum -c
  fi
  chmod 755 $bin.part
  sync
  mv $bin.part $bin
fi
installed=/etc/rancher/k3s/vm-installed-$service
if ! [ -e $installed ]; then
  . /etc/os-release
  case $ID in
  alpine) apk --wait 600 add iptables ;;
  rocky | almalinux)
    dnf -y install "kernel-modules-extra-$(uname -r)" || dnf -y install kernel-modules-extra
    if ! modprobe xt_comment; then
      echo "The kernel was updated: restart the machine, then try again"
      exit 1
    fi
    ;;
  esac
  curl -fsSL --retry 3 -o /tmp/k3s-install.sh https://get.k3s.io
  INSTALL_K3S_SKIP_DOWNLOAD=binary INSTALL_K3S_SKIP_START=true sh /tmp/k3s-install.sh "$role"
  rm /tmp/k3s-install.sh
  touch $installed
fi
if [ -d /run/systemd/system ]; then
  systemctl enable $service
  timeout "$patience" sh -c "systemctl restart $service || until systemctl -q is-active $service; do
    [ \$(systemctl show -P NRestarts $service) -lt 3 ] || exit 1
    sleep 1
  done" || {
    journalctl -u $service -n 50 --no-pager
    exit 1
  }
else
  rc-update -q add $service default
  rc-service -q $service restart 9>&-
fi
[ "$role" = server ] || exit 0
echo "Waiting for Kubernetes"
tls=/var/lib/rancher/k3s/server/tls
ask="curl -fs -o /dev/null --max-time 10 --cacert $tls/server-ca.crt --cert $tls/client-admin.crt --key $tls/client-admin.key"
timeout "$patience" sh -c "until [ -s $tls/client-admin.key ] && $ask https://127.0.0.1:6443/readyz; do sleep 1; done"
home=$(eval echo "~$2")
if ! [ -e "$home/.kube/config" ]; then
  install -d -o "$2" -g "$2" "$home/.kube"
  ln -sf /etc/rancher/k3s/k3s.yaml "$home/.kube/config"
fi
