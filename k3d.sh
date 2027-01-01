# Runs inside the machine as root. "get" downloads k3d and writes down which images it needs, "on USER" makes the nodes if they
# are not there and starts them, "off" stops them, "remove" deletes them. The caller sets nodes to how many there are, and
# patience to the seconds that they have to start.
set -e
PATH=$PATH:/usr/local/bin
exec 9>/run/vm-kube.lock
flock 9
k3d=/usr/local/bin/k3d
images=/etc/rancher/k3d-images
unfinished=/etc/rancher/k3d-unfinished
kubectl=/etc/rancher/k3d-kubectl
server=k3d-vm-server-0
there() {
  [ -x $k3d ] && $k3d cluster get vm >/dev/null 2>&1
}
case $1 in
get)
  mkdir -p /etc/rancher /usr/local/bin
  [ -x /usr/bin/curl ] || apk --wait 600 add curl
  if ! [ -x $k3d ]; then
    latest=$(curl -fsS --retry 3 -o /dev/null -w '%{redirect_url}' https://github.com/k3d-io/k3d/releases/latest)
    from=https://github.com/k3d-io/k3d/releases/download/${latest##*/}
    echo "Downloading $from/k3d-linux-amd64"
    sum=$(curl -fsSL --retry 3 "$from/checksums.txt" | awk '$2 ~ "(^|/)k3d-linux-amd64$" {print $1}')
    fetch k3d "$from/k3d-linux-amd64" $k3d.part
    echo "$sum  $k3d.part" | sha256sum -c
    chmod 755 $k3d.part
    sync
    mv $k3d.part $k3d
  fi
  k3s=$(curl -fsS --retry 3 -o /dev/null -w '%{redirect_url}' https://update.k3s.io/v1-release/channels/stable)
  {
    echo "rancher/k3s:$(echo "${k3s##*/}" | tr + -)"
    $k3d version | awk '$1 == "k3d" {sub("v", "", $3); print "ghcr.io/k3d-io/k3d-tools:" $3}'
  } >$images
  exit
  ;;
off)
  $k3d cluster stop vm
  exit
  ;;
remove)
  ! there || $k3d cluster delete vm
  [ ! -e $images ] || xargs docker rmi <$images || true
  [ ! -L /etc/rancher/k3s/kubectl ] || rm -f /usr/local/bin/kubectl
  [ ! -x $k3d ] || [ "$($k3d cluster list --no-headers | wc -l)" != 0 ] || rm $k3d
  rm -rf /etc/rancher /etc/modules-load.d/vm-k3d.conf /etc/sysctl.d/90-vm-k3d.conf
  exit
  ;;
esac

# Containers cannot load what kube-proxy and flannel need from the kernel, and each node watches many files.
printf '%s\n' br_netfilter overlay vxlan >/etc/modules-load.d/vm-k3d.conf
modprobe -a br_netfilter overlay vxlan
echo 'fs.inotify.max_user_instances = 1024' >/etc/sysctl.d/90-vm-k3d.conf
sysctl -q -p /etc/sysctl.d/90-vm-k3d.conf
if [ -e $unfinished ] && there; then
  $k3d cluster delete vm
fi
export K3D_DEBUG_NODE_WAIT_BACKOFF_LIMIT=$((patience * 2))
if there; then
  $k3d cluster start vm --timeout "${patience}s"
else
  touch $unfinished
  cat >$kubectl <<'END'
#!/bin/sh
if [ "$1" = uncordon ]; then
  until wget -q -O /dev/null http://127.0.0.1:10248/healthz 2>/dev/null; do
    sleep 3
    if ! pidof k3s >/dev/null; then
      echo level=fatal
      kill -9 $PPID
    fi
  done
  exec 2>/dev/null
fi
exec /bin/kubectl "$@"
END
  chmod 755 $kubectl
  create() {
    $k3d cluster create vm --image "$(head -n 1 $images)" --servers 1 --agents $((nodes - 1)) --no-lb --api-port 127.0.0.1:6443 \
      --subnet auto --k3s-arg '--disable=traefik,gateway-api-crd,metrics-server@server:0' --kubeconfig-update-default=false \
      --volume $kubectl:/usr/local/bin/kubectl@server:0 --timeout "${patience}s"
  }
  until=$(($(date +%s) + patience))
  create || {
    [ "$(date +%s)" -lt $until ]
    create
  }
  rm $unfinished
fi
mkdir -p /etc/rancher/k3s
$k3d kubeconfig get vm >/etc/rancher/k3s/k3s.yaml
chmod 644 /etc/rancher/k3s/k3s.yaml
if ! command -v kubectl >/dev/null; then
  docker cp -q $server:/bin/k3s /usr/local/bin/kubectl.part
  mv /usr/local/bin/kubectl.part /usr/local/bin/kubectl
  ln -s /usr/local/bin/kubectl /etc/rancher/k3s/kubectl
fi
link_kubeconfig "$2"
echo "Waiting for the nodes"
timeout "$patience" sh -c "until kubectl wait --for=condition=Ready nodes --all --timeout 60s; do sleep 3; done"
