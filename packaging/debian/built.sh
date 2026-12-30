#!/bin/sh
# Runs the oxhive-vm that packaging/debian/build.sh left in target/release, which does not start on a computer with an older library than
# that of Debian 13. The trials of the image use it to make the hash of a password.
exec docker run --rm -i -v "$(cd "$(dirname "$0")/../../target/release" && pwd):/built:ro" debian:13 /built/oxhive-vm "$@"
