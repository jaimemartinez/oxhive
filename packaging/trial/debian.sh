#!/usr/bin/env bash
# Installs the package in a clean Debian with systemd, in a container that is deleted after, and looks at it working.
# Needs docker and root. Only for a computer that is thrown away: the container has all the privileges.
#
#   packaging/trial/debian.sh DEB [IMAGE] [ssh-first]
#
# SSH is installed after Oxhive or, with ssh-first, before: the service that repairs its settings meets another node.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
deb=$(realpath "$1")
image=${2:-debian:13}
order=${3:-}
name=oxhive-trial-$$
# What the services said goes away with the container.
finish() {
    local r=$?
    if [ "$r" != 0 ]; then
        echo "---- failed: the services of the container ----"
        docker exec "$name" sh -c '
            systemctl --no-pager --failed
            systemctl show -p Id,ActiveState,SubState,Result,NRestarts,ExecMainCode,ExecMainStatus oxhive-keeper "oxhive-keeper-undo-*"
            systemctl status --no-pager --full -n 0 oxhive-keeper "oxhive-keeper-undo-*"
            journalctl --no-pager -o short-precise -n 300 -u oxhive-keeper -u "oxhive-keeper-undo-*"
            journalctl --no-pager -n 60 -p warning' 2>&1 || true
    fi
    docker rm -f "$name" >/dev/null 2>&1 || true
    exit "$r"
}
trap finish EXIT
# The container has no modules: what drives.py looks for has to be there before.
modprobe scsi_debug dev_size_mb=16 2>/dev/null || true
docker run -d --name "$name" --privileged --cgroupns=private --tmpfs /run --tmpfs /tmp "$image" \
    sh -c 'apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -qy systemd systemd-sysv dbus python3 udev >/dev/null && exec /lib/systemd/systemd' >/dev/null
for _ in $(seq 1 120); do
    state=$(docker exec "$name" systemctl is-system-running 2>/dev/null || true)
    case $state in running | degraded) break ;; esac
    sleep 2
done
case $state in running | degraded) ;; *) docker logs "$name" | tail -30; echo "systemd did not start in the container" >&2; exit 1 ;; esac
# The image of the container forbids that a package starts its services. An installed Debian does not have it.
docker exec "$name" rm -f /usr/sbin/policy-rc.d
docker cp "$deb" "$name:/root/oxhive.deb"
docker cp "$here/installed.py" "$name:/root/"
docker cp "$here/drives.py" "$name:/root/"
docker cp "$here/setup.py" "$name:/root/"
ssh() { docker exec -e DEBIAN_FRONTEND=noninteractive "$name" apt-get install -qy --no-install-recommends openssh-server unattended-upgrades nftables iproute2; }
[ "$order" != ssh-first ] || ssh
docker exec -e DEBIAN_FRONTEND=noninteractive "$name" apt-get install -qy /root/oxhive.deb
docker exec "$name" python3 /root/installed.py --throwaway
docker exec "$name" python3 /root/drives.py --throwaway
[ "$order" = ssh-first ] || ssh
docker exec "$name" python3 /root/setup.py --throwaway
# Port 80 for the authority of the certificate: it is off, it leads to Oxhive, and it leaves with the package.
cat >"${TMPDIR:-/tmp}/$name.py" <<'EOF'
import os, socketserver
at = "/run/oxhive/acme.sock"
class One(socketserver.StreamRequestHandler):
    def handle(self):
        while self.rfile.readline().strip():
            pass
        self.wfile.write(b"HTTP/1.0 200 OK\r\nContent-Length: 5\r\n\r\nproof")
server = socketserver.UnixStreamServer(at, One)
server.timeout = 60
server.handle_request()
os.remove(at)
EOF
docker cp "${TMPDIR:-/tmp}/$name.py" "$name:/var/tmp/acme.py"
rm "${TMPDIR:-/tmp}/$name.py"
docker exec "$name" sh -ec '
    chmod 644 /var/tmp/acme.py
    # With `!` alone, `sh -e` would go on.
    never() { if "$@" 2>/dev/null; then echo "this should not work: $*"; exit 1; fi; }
    systemctl is-active --quiet oxhive.service
    never systemctl is-active --quiet oxhive-acme.socket
    # Nobody else can take its place, nor look.
    never runuser -u nobody -- touch /run/oxhive/acme.sock
    never runuser -u nobody -- ls /run/oxhive
    systemctl enable --now oxhive-acme.socket
    runuser -u oxhive -- python3 /var/tmp/acme.py &
    sleep 2
    got=$(python3 -c "import urllib.request as u; print(u.urlopen(\"http://127.0.0.1/proof\", timeout=10).read().decode())") || { journalctl --no-pager -n 30 -u oxhive-acme.service; exit 1; }
    [ "$got" = proof ]'
echo "ok   port 80 leads to where Oxhive asks for its certificate"
# Taking it away has to work there too.
docker exec -e DEBIAN_FRONTEND=noninteractive "$name" apt-get purge -qy oxhive
echo "ok   it is removed"
docker exec "$name" sh -c '! systemctl is-active --quiet oxhive-acme.socket && ! systemctl is-active --quiet oxhive-acme.service'
echo "ok   and port 80 is closed"
