#!/bin/bash
# The UPS of the node against the real server of NUT that Debian 13 has, with a battery made of a file: with current,
# without it, with little left, and its server gone. As a user with sudo, in a computer that is thrown away: it installs NUT.
#
#     THROWAWAY=1 packaging/trial/ups.sh
set -euo pipefail
[ "${THROWAWAY:-}" = 1 ] || { echo "Only for a computer that is thrown away: it installs NUT"; exit 2; }
w=$(mktemp -d)
trap 'sudo upsdrvctl stop >/dev/null 2>&1 || true; sudo pkill -x upsd || true; rm -rf "$w"' EXIT
command -v upsd >/dev/null || { sudo apt-get update -q; sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy --no-install-recommends nut-server; }
dpkg-query -W nut-server
sudo systemctl stop nut-server nut-driver.target nut-driver-enumerator.path nut-driver-enumerator.service 2>/dev/null || true
cat > "$w/cut.seq" <<'S'
ups.status: OL CHRG
battery.charge: 100
battery.runtime: 1800
TIMER 8
ups.status: OB DISCHRG
battery.charge: 61.5
TIMER 8
ups.status: OB DISCHRG LB
battery.charge: 9
battery.runtime: 70
TIMER 8
S
echo 'MODE=netserver' > "$w/nut.conf"
printf '[rack]\ndriver = dummy-ups\nport = cut.seq\ndesc = "made of a file"\n' > "$w/ups.conf"
echo 'LISTEN 127.0.0.1 3493' > "$w/upsd.conf"
: > "$w/upsd.users"
sudo install -o root -g nut -m 640 "$w"/* /etc/nut/
sudo install -d -o nut -g nut /run/nut
cargo build --locked -p oxhive-vm --lib --tests
sudo upsdrvctl start
sudo upsd
for _ in {1..30}; do upsc rack ups.status 2>/dev/null && break; sleep 1; done
OXHIVE_TEST_NUT=3493 cargo test --locked -p oxhive-vm --lib -- --exact --ignored --nocapture ups::tests::a_real_server_of_nut 2>&1 | tee "$w/said" || true
grep -q "^test result: ok. 1 passed" "$w/said" || { echo "FAILED"; exit 1; }
