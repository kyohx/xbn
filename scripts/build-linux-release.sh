#!/bin/sh
set -eu

# Use the same container preparation and standalone build paths as Linux CI.
sh /source/scripts/test-linux.sh prepare
sh scripts/test-linux.sh prepare-distribution
python3 scripts/build-cached-standalone.py

tag=$1
target=$(rustc -vV | sed -n 's/^host: //p')
archive="xbn-$tag-$target.tar.gz"
tar -czf "/dist/$archive" -C "$CARGO_TARGET_DIR/standalone" xbn

# Verify the binary as shipped, including its executable permission.
unpacked=$(mktemp -d)
trap 'rm -rf "$unpacked"' EXIT
tar -xzf "/dist/$archive" -C "$unpacked"
actual=$("$unpacked/xbn" --version)
if [ "$actual" != "XBN $tag" ]; then
    printf 'Expected XBN %s, got %s\n' "$tag" "$actual" >&2
    exit 1
fi
sh tests/linux-standalone.sh "$unpacked/xbn"
