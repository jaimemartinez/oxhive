#!/bin/bash
# fits.sh NAME ...   tries the changes of edits.py on every version of QEMU that apt has the source of, builds
# those of the 10.0 branch, and says how much each change adds. Works in the current folder, only for a runner.
set -o pipefail
here=$(dirname "$(readlink -f "$0")")
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
printf '| version of Debian | changes | build |\n|---|---|---|\n' >table
for v in $(apt-cache showsrc qemu | sed -n 's/^Version: //p' | sort -uV); do
    rm -rf qemu qemu-*/ build
    apt-get source -q "qemu=$v" >source.log 2>&1 && mv qemu-*/ qemu || { tail -5 source.log; echo "| $v | no source | |" >>table; continue; }
    out=patches-${v//[:~+]/_} built=
    if python3 "$here/edits.py" qemu "$out" "$@" >edits.log 2>&1; then
        fits="all fit"
        case $v in 1:10.0.*)
            mkdir build
            if (cd build && ../qemu/configure --target-list=aarch64-softmmu --disable-docs --disable-werror --disable-tools \
                    --disable-install-blobs && ninja qemu-system-aarch64) >build.log 2>&1; then built=yes; else built=FAILED bad=1; grep -A8 error: build.log | head -60; fi ;;
        esac
    else
        fits="$(grep -c ': found [0-9]* times:$' edits.log) places changed, $(grep -c ': no such file$' edits.log) files gone"
        case $v in 1:10.0.*) bad=1 ;; esac
        printf '\n===== %s\n' "$v"
        grep -q '^FAILED' edits.log && sed -n '/^FAILED/,$p' edits.log || tail -20 edits.log
    fi
    echo "| $v | $fits | $built |" >>table
    last=$out
    [[ $v = 1:10.0.* ]] && ours=$out
done
{
    cat table
    printf '\n| change | files | lines added | taken away |\n|---|---|---|---|\n'
    for p in "${ours:-$last}"/*.patch; do
        echo "| $(basename "$p" .patch) | $(grep -c '^+++ ' "$p") | $(grep '^+' "$p" | grep -vcE '^\+(\+\+ .*)?$') | $(grep '^-' "$p" | grep -vcE '^-(-- .*)?$') |"
    done
} | tee -a "$summary"
# Nothing tried is not a good result.
grep -q 'all fit' table || { echo "FAILED: they fit nowhere"; bad=1; }
grep -q '^| 1:10\.0\..*| yes |$' table || { echo "FAILED: none of the 10.0 branch was built"; bad=1; }
exit ${bad:-0}
