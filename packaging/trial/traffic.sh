#!/bin/bash
# The units of oxhive-trace, with the same trial as its tests: whether what systemd leaves it is enough, that it is not
# root, that killed it leaves nothing, and that it ends by itself. As root:
#
#   traffic.sh PROGRAM TEST        target/debug/oxhive-trace and the test `node`, already built
#
# The units have a name of their own and are only in /run, the program is in /usr/local/bin, and all of it is deleted at
# the end. The network of the node is not touched.
set -euo pipefail
program=$(realpath "$1") trial=$(realpath "$2") name=oxttest-units
here=$(dirname "$(realpath "$0")")/../systemd units=/run/systemd/system
clean() {
    systemctl stop $name.socket $name.service 2>/dev/null || true
    rm -f $units/$name.socket $units/$name.service /usr/local/bin/$name-program
    systemctl daemon-reload
    systemctl reset-failed $name.service 2>/dev/null || true
}
trap clean EXIT
install -m 0755 "$program" /usr/local/bin/$name-program
sed "s|/run/oxhive-trace/|/run/$name/|" "$here/oxhive-trace.socket" >$units/$name.socket
sed "s|/usr/lib/oxhive/oxhive-trace serve|/usr/local/bin/$name-program serve --user root|; s|oxhive-trace.socket|$name.socket|; s|^\[Service\]|&\nNetworkNamespacePath=/run/netns/oxttest-$name-node|" "$here/oxhive-trace.service" >$units/$name.service
systemctl daemon-reload
systemctl start $name.socket
! systemctl is-active --quiet $name.service || { echo "FAIL it runs before anybody asks"; exit 1; }
(sleep 6; pid=$(systemctl show -p MainPID --value $name.service); ps -o user:20=,args= -p "$pid"; grep -h CapEff "/proc/$pid/status") &
OXTTEST_UNIT=$name "$trial" --ignored --exact --nocapture outside || { journalctl -u $name.service -n 20 --no-pager; exit 1; }
sleep 1
left=$(cat "/sys/fs/cgroup/system.slice/$name.service/cgroup.procs" 2>/dev/null | xargs -r ps -o args= -p | grep nft || true)
[ -z "$left" ] || { echo "FAIL left behind: $left"; exit 1; }
for _ in $(seq 60); do systemctl is-active --quiet $name.service || break; sleep 1; done
! systemctl is-active --quiet $name.service || { echo "FAIL it does not end when nobody asks"; exit 1; }
systemctl is-active --quiet $name.socket || { echo "FAIL its socket is gone"; exit 1; }
echo "ALL GOOD"
