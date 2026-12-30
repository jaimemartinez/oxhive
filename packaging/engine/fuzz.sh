#!/bin/bash
# fuzz.sh DEVICE SECONDS: looks for bytes with which a device breaks a law. Ends with an error if it finds some, and leaves them in fuzz/artifacts.
# It needs a C++ compiler (g++), for the library of the fuzzer.
set -euo pipefail
cd "$(dirname "$0")/fuzz"
mkdir -p "corpus/$1" artifacts
# What cargo-fuzz passes to the compiler, without needing it nor another compiler.
export RUSTFLAGS="--cfg fuzzing -Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4 -Cllvm-args=-sanitizer-coverage-inline-8bit-counters -Cllvm-args=-sanitizer-coverage-pc-table -Cllvm-args=-sanitizer-coverage-trace-compares -Ccodegen-units=1"
TARGET=$(rustc -vV | sed -n 's/^host: //p')
cargo build --locked --release --target "$TARGET"
DEVICE=$1 "target/$TARGET/release/oxhive-engine-fuzz" -max_total_time="$2" -max_len=4096 -len_control=20 -timeout=20 -rss_limit_mb=2048 -artifact_prefix=artifacts/ "corpus/$1"
