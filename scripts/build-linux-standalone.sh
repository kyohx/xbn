#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

case "$(uname -s):$(uname -m)" in
    Linux:aarch64) arch=aarch64 ;;
    Linux:x86_64) arch=x86_64 ;;
    *) printf 'This build requires an ARM64 or x86-64 Linux host.\n' >&2; exit 1 ;;
esac

host="$arch-unknown-linux-gnu"
target="$arch-unknown-linux-musl"
if [ "$(rustc -vV | sed -n 's/^host: //p')" != "$host" ]; then
    printf 'This build requires the %s Rust host toolchain.\n' "$host" >&2
    exit 1
fi

sysroot=$(rustc --print sysroot)
musl_libdir=$(rustc --print target-libdir --target "$target")/self-contained
if [ ! -f "$musl_libdir/libc.a" ] || ! command -v musl-gcc >/dev/null; then
    printf 'Install musl-gcc and run rustup target add %s.\n' "$target" >&2
    exit 1
fi
set -- "$sysroot"/lib/libLLVM.so.*
if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
    printf 'Could not identify the LLVM shared library in %s.\n' "$sysroot/lib" >&2
    exit 1
fi
llvm=$1

target_dir=${CARGO_TARGET_DIR:-target}
case "$arch" in
    aarch64) CC_aarch64_unknown_linux_musl=musl-gcc; export CC_aarch64_unknown_linux_musl ;;
    x86_64) CC_x86_64_unknown_linux_musl=musl-gcc; export CC_x86_64_unknown_linux_musl ;;
esac
cargo build --locked --target-dir "$target_dir" --target "$target" --release -p xb-runtime
cargo build --locked --target-dir "$target_dir" --target "$host" --release -p xbn

output_dir="$target_dir/standalone"
mkdir -p "$output_dir"
bundle=$(mktemp -d "$output_dir/.bundle.XXXXXXXX")
trap 'rm -rf "$bundle"' EXIT
cp "$target_dir/$host/release/xbn" "$bundle/xbn"
printf '%s' "${llvm##*/}" > "$bundle/llvm-name"
rustc --target "$target" --edition 2024 --emit obj -O \
    crates/runtime/src/startup.rs -o "$bundle/startup.o"

# The ELF loader ignores trailing data. See standalone.rs for the payload format.
append_file() {
    size=$(wc -c < "$1")
    printf '%020d' "$size"
    cat "$1"
}
offset=$(wc -c < "$bundle/xbn")
{
    append_file "$bundle/llvm-name"
    append_file "$sysroot/lib/rustlib/$host/bin/rust-lld"
    append_file "$llvm"
    for file in crt1.o crti.o crtbegin.o crtend.o crtn.o libc.a libunwind.a; do
        append_file "$musl_libdir/$file"
    done
    append_file "$target_dir/$target/release/libxb_runtime.a"
    append_file "$bundle/startup.o"
    printf '%020dXBN-LINUX-BUNDLE-v1' "$offset"
} >> "$bundle/xbn"
mv -fT "$bundle/xbn" "$output_dir/xbn"
printf 'Standalone compiler: %s/xbn\n' "$output_dir"
