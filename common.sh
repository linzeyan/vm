# Stands before the scripts that install something.
progress() { # what, bytes that are there, bytes of all
  [ "$3" = 0 ] || echo "dlstatus:$1:$(($2 * 100 / $3))"
}

fetch() { # what, URL, file
  size=$(curl -fsSLI --retry 3 "$2" | tr -d '\r' | awk 'tolower($1) == "content-length:" {n = $2} END {print n + 0}')
  curl -fsSL --retry 3 -o "$3" "$2" &
  while kill -0 $! 2>/dev/null; do
    [ ! -e "$3" ] || progress "$1" "$(stat -c %s "$3")" "$size"
    sleep 1
  done
  wait $!
}

# dnf, zypper and pacman say before they begin how much they will download. What is in their folders tells how much they have,
# and after that they count what they install. apk counts both itself.
watched() { # what, folders, command
  local what=$1 folders=$2 said=/run/vm-install before= most=0 pid now
  shift 2
  LC_ALL=C "$@" > >(tee $said | awk '!/^[0-9]+\/[0-9]+ install$/ { print; fflush() }') 2>&1 &
  pid=$!
  while kill -0 $pid 2>/dev/null; do
    sleep 1
    set -- $(awk '
      match(tolower($0), /(download size:|need to download) +[0-9.]+ [kmg]/) {
        n = split(tolower(substr($0, RSTART, RLENGTH)), word, " ")
        all = word[n - 1] * (word[n] == "g" ? 1048576 : word[n] == "m" ? 1024 : 1)
      }
      $1 ~ "^[0-9]+/[0-9]+$" && $2 == "install" { split($1, part, "/"); bytes = part[1] * 100 / part[2] }
      /^Packages \([0-9]+\)/ { of = $2; gsub(/[()]/, "", of) }
      /^installing / && of { done = ++count * 100 / of }
      /[Ii]nstalling/ && !/^\([0-9]+\/[0-9]+\) Installing [^:]*$/ && match($0, /[0-9]+\/ *[0-9]+/) {
        split(substr($0, RSTART, RLENGTH), part, "/")
        done = part[1] * 100 / part[2]
      }
      END { printf "%d %d %d", bytes, done, all }' $said)
    if [ "$1" != 0 ]; then
      progress "$what" "$1" 100
    elif [ "$2" != 0 ]; then
      echo "pmstatus:$what:$2"
    elif [ "$3" != 0 ]; then
      now=$(du -skc $folders 2>/dev/null | awk 'END {print $1 + 0}')
      before=${before:-$now}
      [ $((now - before)) -le $most ] || most=$((now - before))
      progress "$what" $((most < $3 ? most : $3)) "$3"
    fi
  done
  wait $pid
}

link_kubeconfig() { # user
  home=$(eval echo "~$1")
  if ! [ -e "$home/.kube/config" ]; then
    install -d -o "$1" -g "$1" "$home/.kube"
    ln -sf /etc/rancher/k3s/k3s.yaml "$home/.kube/config"
  fi
}
