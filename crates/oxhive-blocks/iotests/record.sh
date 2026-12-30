#!/bin/bash
# Makes stand-ins that write down how each program is called, and then become it.
#   record.sh FOLDER LOG PROGRAM...
# A line of LOG: last folder of TEST_DIR, name of the program and its arguments, with tabs between them.
# Inside of each one, \\ \t \n and \r stand for a backslash, a tab, an end of line and a carriage return.
set -euo pipefail

die() { echo "record.sh: $*" >&2; exit 1; }

[[ $# -ge 3 ]] || { echo "usage: record.sh FOLDER LOG PROGRAM..." >&2; exit 2; }
mkdir -p -- "$1"
folder=$(realpath -- "$1")
log=$(realpath -m -- "$2")
shift 2

declare -A seen=()
for program; do
    name=${program##*/}
    [[ $program == /* ]] || die "$program is not a whole path"
    [[ -f $program && -x $program ]] || die "$program is not a program"
    [[ ! $program -ef $folder/$name ]] || die "$program would be its own stand-in"
    [[ -z ${seen[$name]-} ]] || die "there are two programs with the name $name"
    seen[$name]=1
done
: >> "$log"

for program; do
    new=$(mktemp -- "$folder/.record.XXXXXX")
    {
        # -p: nothing from the environment (BASH_ENV, SHELLOPTS) may change what a stand-in does.
        echo '#!/bin/bash -p'
        printf 'log=%q\nprogram=%q\n' "$log" "$program"
        cat <<'STAND_IN'
record() {
    local LC_ALL=C folder=${TEST_DIR-} line='' word
    while [[ $folder == */ ]]; do folder=${folder%/}; done
    for word in "${folder##*/}" "${program##*/}" "$@"; do
        word=${word//\\/\\\\}
        word=${word//$'\t'/\\t}
        word=${word//$'\n'/\\n}
        word=${word//$'\r'/\\r}
        line+=$'\t'$word
    done
    line=${line:1}
    # Bash writes a short line at once, but cuts a long one: dd gathers it and writes it whole.
    if ((${#line} < 1000)); then
        printf '%s\n' "$line" >> "$log"
    else
        printf '%s\n' "$line" | dd of="$log" bs=16M iflag=fullblock oflag=append conv=notrunc status=none
    fi
}
# A call that is not written down would make a test seem to need less than it does.
record "$@" || { echo "$0: cannot write to $log" >&2; exit 125; }
exec -a "$0" "$program" "$@"
STAND_IN
    } > "$new"
    chmod 755 -- "$new"
    mv -fT -- "$new" "$folder/${program##*/}"
done
