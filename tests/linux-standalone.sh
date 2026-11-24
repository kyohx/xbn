#!/bin/sh
set -eu

compiler=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
cd "$(dirname "$0")/.."
workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT
fixtures=tests/fixtures/smoke

# Run a relocated copy without a toolchain on PATH or a separate runtime.
mkdir "$workdir/isolated"
xbn="$workdir/isolated/xbn"
cp "$compiler" "$xbn"
standalone_build() {
    env -u XBN_RUNTIME PATH=/nonexistent "$xbn" build "$@"
}

cp examples/hello.xbn "$workdir/hello.xbn"
standalone_build "$workdir/hello.xbn"
test "$("$workdir/hello")" = 30

standalone_build "$workdir/hello.xbn" -o "$workdir/custom output"
test "$("$workdir/custom output")" = 30
readelf -lW "$workdir/custom output" > "$workdir/program-headers"
if grep -q INTERP "$workdir/program-headers"; then
    printf 'The linked executable requires an ELF interpreter.\n' >&2
    exit 1
fi

# Leave a previous output intact if the source fails to compile.
printf 'func main(\n' > "$workdir/broken.xbn"
if standalone_build "$workdir/broken.xbn" -o "$workdir/custom output" 2> "$workdir/stderr"; then
    exit 1
fi
test "$("$workdir/custom output")" = 30

# Keep the object output path available on the same distribution binary.
standalone_build --emit=obj "$workdir/hello.xbn"
readelf -h "$workdir/hello.o" > "$workdir/object-header"
grep -q 'REL (Relocatable file)' "$workdir/object-header"

build() {
    standalone_build "$1" -o "$workdir/program"
}
. ./tests/linux-stdlib.sh
. ./tests/standalone-execution.sh
printf 'Standalone Linux build tests passed\n'
