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

# Adding an unused function and its data must not change the linked ELF.
# A function used as a value and its literal must survive linker GC.
cat > "$workdir/function-sections.xbn" <<'XBN'
func selected(n: int) -> int
    print("kept section literal")
    return n + 1
endfunc

func main()
    let call = selected
    print(call(41))
endfunc
XBN
standalone_build "$workdir/function-sections.xbn"
cp "$workdir/function-sections" "$workdir/function-sections-short"
cat >> "$workdir/function-sections.xbn" <<'XBN'

func unused(n: int) -> int
    print("unreferenced section literal")
    return n + 100
endfunc
XBN
standalone_build --emit=obj "$workdir/function-sections.xbn"
standalone_build "$workdir/function-sections.xbn"
test "$("$workdir/function-sections")" = "$(printf 'kept section literal\n42')"
cmp "$workdir/function-sections-short" "$workdir/function-sections"
readelf -sW "$workdir/function-sections.o" > "$workdir/function-sections-object-symbols"
readelf -sW "$workdir/function-sections" > "$workdir/function-sections-exe-symbols"
object_functions=$(awk '$NF ~ /^xb_fn_[0-9]+$/ && $7 != "UND" { count++ } END { print count+0 }' "$workdir/function-sections-object-symbols")
linked_functions=$(awk '$NF ~ /^xb_fn_[0-9]+$/ && $7 != "UND" { count++ } END { print count+0 }' "$workdir/function-sections-exe-symbols")
test "$object_functions" -gt "$linked_functions"
test "$linked_functions" -ge 1

# A program without thread operations must not retain the concrete resource
# destructors. Generic RawVec symbols may have aliases for other element
# types at the same address; do not mistake them for thread runtime code.
awk '$4 == "FUNC" && $7 != "UND" &&
    ($NF ~ /^xb_thread_(op|finish_main)$/ ||
     $NF ~ /7managed7threads.*5Right5close/ ||
     $NF ~ /9drop_glue.*7managed7threads(8Receiver|5Queue|7Outcome)/ ||
     $NF ~ /9drop_glue.*7managed15thread_transfer(8JsonNode|4Node|5Graph)/ ||
     $NF ~ /3Arc.*7managed(7threads(6Shared|6Worker)|15thread_transfer5Graph).*9drop_slow/) {
    print "Unused thread resource processing remains:", $NF > "/dev/stderr"
    retained = 1
} END { exit retained }' "$workdir/function-sections-exe-symbols"

build() {
    standalone_build "$1" -o "$workdir/program"
}
. ./tests/linux-stdlib.sh
. ./tests/standalone-execution.sh
python=$(command -v python3)
env -u XBN_RUNTIME PATH=/nonexistent "$python" tests/thread-integration.py "$xbn" --standalone --shared-tcp
printf 'Standalone Linux build tests passed\n'
