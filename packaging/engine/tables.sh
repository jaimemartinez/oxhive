#!/usr/bin/env bash
# Whether our tables are, byte by byte, those of a QEMU that runs: it asks it for them, writes ours and compares them.
#
#   packaging/engine/tables.sh QEMU OURS FOLDER      OURS has the examples `tables` and `smbios` of oxhive-engine-tables, already built
#
# It wants python3 and swtpm.
set -euo pipefail
here=$(dirname "${BASH_SOURCE[0]}")
program=$1 ours=$2 at=$3
mkdir -p "$at"
"$program" --version | head -1
# Without these, a machine would lack a table and it would look like our fault.
for d in "device tpm-tis" "device tpm-crb" "device vmgenid" "device vmclock" "device pxb-pcie" "device virtio-net-pci" "tpmdev emulator" "object memory-backend-ram"; do
    grep -qw -- "${d#* }" <<<"$("$program" -machine none "-${d% *}" help 2>&1)" || { echo "this program has no ${d#* }"; exit 1; }
done
rm -rf "$at/original" "$at/ours"
mapfile -t names < <(python3 -B "$here/tables.py" names)
python3 -B "$here/tables.py" "$program" "$at/original" "${names[@]}" >"$at/original.log"
python3 -B "$here/tables.py" ours "$ours/tables" "$at/ours"
python3 -B "$here/tables.py" our-bios "$ours/smbios" "$at/ours"
bad=0
python3 -B "$here/tables.py" compare "$at/original" "$at/ours" || bad=1
python3 -B "$here/tables.py" compare-bios "$at/original" "$at/ours" || bad=1
exit $bad
