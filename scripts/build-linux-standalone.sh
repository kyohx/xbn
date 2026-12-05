#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
. ./scripts/ci-timing.sh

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
linker="$sysroot/lib/rustlib/$host/bin/rust-lld"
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
# Defer Thin LTO until rust-lld can see both the runtime and Rust's main shim.
(
    if [ "${CARGO_ENCODED_RUSTFLAGS+x}" ]; then
        separator=$(printf '\037')
        CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$separator}-Clinker-plugin-lto"
        export CARGO_ENCODED_RUSTFLAGS
    else
        RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Clinker-plugin-lto"
        export RUSTFLAGS
    fi
    CARGO_PROFILE_DISTRIBUTION_RUNTIME_LTO=off xbn_time 'Standalone runtime Cargo build' cargo build --locked \
        --target-dir "$target_dir" --target "$target" --profile distribution-runtime -p xb-runtime
)
xbn_time 'Standalone compiler Cargo build' cargo build --locked --target-dir "$target_dir" --target "$host" --release -p xbn

output_dir="$target_dir/standalone"
mkdir -p "$output_dir"
bundle=$(mktemp -d "$output_dir/.bundle.XXXXXXXX")
trap 'rm -rf "$bundle"' EXIT
cp "$target_dir/$host/release/xbn" "$bundle/xbn"
printf '%s' "${llvm##*/}" > "$bundle/llvm-name"
xbn_time 'Standalone startup generation' rustc --target "$target" --edition 2024 --emit obj -O -C linker-plugin-lto \
    crates/runtime/src/startup.rs -o "$bundle/startup.bc"
xbn_time 'Standalone runtime combination' "$linker" -flavor gnu -r \
    -o "$bundle/runtime.o" "$bundle/startup.bc" \
    --whole-archive "$target_dir/$target/distribution-runtime/libxb_runtime.a" --no-whole-archive
strip --strip-debug "$bundle/runtime.o"

# The ELF loader ignores trailing data. See standalone.rs for the payload format.
append_file() {
    size=$(wc -c < "$1")
    printf '%020d' "$size"
    cat "$1"
}
offset=$(wc -c < "$bundle/xbn")
assembly_started=$(date +%s)
{
    append_file "$bundle/llvm-name"
    append_file "$linker"
    append_file "$llvm"
    for file in crt1.o crti.o crtbegin.o crtend.o crtn.o libc.a libunwind.a; do
        append_file "$musl_libdir/$file"
    done
    append_file "$bundle/runtime.o"
    printf '%020dXBN-LINUX-BUNDLE-v2' "$offset"
} >> "$bundle/xbn"
mv -fT "$bundle/xbn" "$output_dir/xbn"
xbn_record_timing 'Standalone ELF assembly' "$assembly_started" 0
printf 'Built xbn: %s/xbn\n' "$output_dir"
