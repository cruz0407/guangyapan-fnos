#!/bin/sh
# Minimal POSIX entry point for the zero-dependency Rust FPK packager.
# Builds packaging/fpk-packager (offline; no external crates) and forwards args.
set -eu
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
crate="$script_dir/fpk-packager"
cargo build --release --offline --manifest-path "$crate/Cargo.toml" >&2
bin="$crate/target/release/fpk-packager"
if [ ! -x "$bin" ] && [ -x "$bin.exe" ]; then
    bin="$bin.exe"
fi
exec "$bin" "$@"
