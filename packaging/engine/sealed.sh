#!/usr/bin/env bash
# Judges programs of ours with the tests of QEMU where nothing can go out. Run it from a clone, in a computer with docker that is thrown away afterwards.
#
#   packaging/engine/sealed.sh PROGRAMS OUT [FAMILY...]       see theirs.sh for each
#
# One container has network: it installs packages and brings the sources and what the tests start, and it judges nothing. What it leaves goes to a second one, which compiles
# and runs: no network, no docker, no token, the sources and the system only to be read, and a folder of its own to write in.
# PART, MINUTES, SECONDS_EACH, JOBS, REPEAT, CALIBRATE, EXPERIMENTS and STATES go through to them.
set -euo pipefail
src=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
ours=$(realpath -e "${1:?the folder with our programs}") out=$(realpath -m "${2:?where the results go}")
shift 2
mkdir -p "$out"
id=judge-$$ status=0
trap 'docker rm -f "$id-fetch" "$id-closed" "$id-net" >/dev/null 2>&1; docker image rm "$id" >/dev/null 2>&1; docker volume rm "$id" >/dev/null 2>&1' EXIT
docker volume create "$id" >/dev/null
common=(-v "$id:/own" -v "$src:/src:ro" -v "$ours:/programs:ro" -w /own -e LC_ALL=C.UTF-8)
for v in PART MINUTES SECONDS_EACH JOBS REPEAT CALIBRATE EXPERIMENTS STATES; do [ -z "${!v:-}" ] || common+=(-e "$v=${!v}"); done
programs=/programs
[ -z "${CALIBRATE:-}" ] || programs=/own/ours
docker run --name "$id-fetch" "${common[@]}" debian:13 bash -c 'mkdir -p /own/ours && exec bash /src/packaging/engine/theirs.sh fetch "$@"' - /own/work "$programs" /own/fetched "$@"
docker commit "$id-fetch" "$id" >/dev/null

# That the check can be believed: where everything is open it has to find everything. The token is not a real one.
fake=$(mktemp -d)
mkdir "$fake/.git"
echo "extraheader = nothing real" >"$fake/.git/config"
said=$(docker run --rm -v "$fake:/src" -v "$src/packaging/engine/closed.py:/closed.py:ro" -v /var/run/docker.sock:/var/run/docker.sock "$id" python3 -B /closed.py || true)
for what in network token docker sources system; do
    grep -q "^open: $what:" <<<"$said" || { echo "the check does not find $what open where it is" >&2; exit 1; }
done
echo "the check finds the network, a token, docker, the sources and the system where they are open"

kvm=()
[ ! -e /dev/kvm ] || kvm=(--device /dev/kvm)
# The network of the closed container is made by another one, that has none either and does nothing else: only the loopback, with one more
# address and the multicast also inside it, since some tests want an address that is not 127.0.0.1. Who judges cannot change it.
docker run -d --name "$id-net" --network none --cap-drop ALL --cap-add NET_ADMIN --security-opt no-new-privileges --sysctl net.ipv6.conf.lo.disable_ipv6=0 "$id" sleep infinity >/dev/null
docker exec "$id-net" sh -ec 'ip address add 192.0.2.1/32 dev lo; ip link set lo multicast on; ip route add 224.0.0.0/4 dev lo'
docker run --name "$id-closed" --network "container:$id-net" --read-only --tmpfs /tmp:exec,mode=1777 --tmpfs /run:exec --tmpfs /var/tmp:exec,mode=1777 --shm-size 2g \
    --security-opt no-new-privileges --cap-drop ALL --cap-add CHOWN --cap-add DAC_OVERRIDE --cap-add FOWNER --cap-add SETUID --cap-add SETGID --cap-add KILL --cap-add SYS_PTRACE \
    "${kvm[@]}" "${common[@]}" -v "$out:/results" -e HOME=/own/home "$id" bash -c 'mkdir -p /own/home && exec bash /src/packaging/engine/theirs.sh judge "$@"' - /own/work "$programs" /results "$@" || status=$?
exit "$status"
