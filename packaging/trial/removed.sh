#!/usr/bin/env bash
# Port 80, which leads to where Oxhive asks for its certificate, and then the package goes away, in the node where it is installed.
#
#   packaging/trial/removed.sh --throwaway
#
# As root. Only for a computer that is thrown away after: it takes Oxhive away.
set -euo pipefail
[ "${1:-}" = --throwaway ] || { echo "Only for a computer that is thrown away after: --throwaway" >&2; exit 2; }
answer=$(mktemp /var/tmp/acme-XXXXXX.py)
trap 'rm -f "$answer"' EXIT
cat >"$answer" <<'EOF'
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
chmod 644 "$answer"
# With `!` alone, `set -e` would go on.
never() { if "$@" 2>/dev/null; then echo "FAIL this should not work: $*"; exit 1; fi; }
systemctl is-active --quiet oxhive.service
never systemctl is-active --quiet oxhive-acme.socket
# Nobody else can take its place, nor look.
never runuser -u nobody -- touch /run/oxhive/acme.sock
never runuser -u nobody -- ls /run/oxhive
systemctl enable --now oxhive-acme.socket
runuser -u oxhive -- python3 "$answer" &
sleep 2
got=$(python3 -c 'import urllib.request as u; print(u.urlopen("http://127.0.0.1/proof", timeout=10).read().decode())') || { journalctl --no-pager -n 30 -u oxhive-acme.service; exit 1; }
[ "$got" = proof ]
echo "ok   port 80 leads to where Oxhive asks for its certificate"
DEBIAN_FRONTEND=noninteractive apt-get purge -qy oxhive >/dev/null
test -d /var/lib/oxhive
echo "ok   it is removed, and what is of the person stays"
never systemctl is-active --quiet oxhive.service
never systemctl is-active --quiet oxhive-acme.socket
never systemctl is-active --quiet oxhive-acme.service
echo "ok   and port 80 is closed"
