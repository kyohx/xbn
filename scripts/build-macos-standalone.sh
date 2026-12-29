#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
. ./scripts/ci-timing.sh

case "$(uname -s):$(uname -m)" in
    Darwin:arm64) arch=arm64; host=aarch64-apple-darwin ;;
    *) printf 'This build requires macOS ARM64 (Apple Silicon, without Rosetta). Intel Macs are not supported.\n' >&2; exit 1 ;;
esac
if [ "$(rustc -vV | sed -n 's/^host: //p')" != "$host" ]; then
    printf 'This build requires the %s Rust host toolchain.\n' "$host" >&2
    exit 1
fi
sysroot=$(rustc --print sysroot)
linker="$sysroot/lib/rustlib/$host/bin/rust-lld"
llvm="$sysroot/lib/libLLVM.dylib"
sdk_version=$(xcrun --sdk macosx --show-sdk-version)
deployment_target=$(rustc --print deployment-target)
MACOSX_DEPLOYMENT_TARGET=${deployment_target#MACOSX_DEPLOYMENT_TARGET=}
export MACOSX_DEPLOYMENT_TARGET

target_dir=${CARGO_TARGET_DIR:-target}
mkdir -p "$target_dir"
target_dir=$(cd "$target_dir" && pwd)
output_dir="$target_dir/standalone"
mkdir -p "$output_dir"
bundle=$(mktemp -d "$output_dir/.macos-bundle.XXXXXXXX")
trap 'rm -rf "$bundle"' EXIT
runtime_archive="$target_dir/$host/distribution-runtime/libxb_runtime.a"
runtime="$bundle/libxb_runtime.a"
runtime_build=$(
    # Use the Rust toolchain for Rust LTO; keep Apple Clang dependencies as Mach-O.
    if [ "${CARGO_ENCODED_RUSTFLAGS+x}" ]; then
        separator=$(printf '\037')
        export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$separator}-Clinker-plugin-lto"
    else
        export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Clinker-plugin-lto"
    fi
    export CFLAGS_aarch64_apple_darwin="${CFLAGS_aarch64_apple_darwin:+$CFLAGS_aarch64_apple_darwin }-fno-lto"
    export CXXFLAGS_aarch64_apple_darwin="${CXXFLAGS_aarch64_apple_darwin:+$CXXFLAGS_aarch64_apple_darwin }-fno-lto"
    export CARGO_PROFILE_DISTRIBUTION_RUNTIME_LTO=off
    xbn_time 'Standalone runtime Cargo build' cargo rustc --locked --target-dir "$target_dir" --target "$host" \
    --profile distribution-runtime -p xb-runtime -- --print native-static-libs 2>&1) || {
    printf '%s\n' "$runtime_build" >&2
    exit 1
}

printf '%s\n' "$runtime_build" >&2

# The probe resolves every runtime import at the intended deployment target.
# The compiler driver supplies libSystem itself.
native_libs=$(printf '%s\n' "$runtime_build" | sed -n 's/^note: native-static-libs: //p' |
    sed -E 's/(^| )-lSystem( |$)/ /')
xbn_time 'Standalone open-world ThinLTO' python3 scripts/package-macos-runtime.py \
    "$runtime_archive" "$runtime" "$linker" "$MACOSX_DEPLOYMENT_TARGET" "$sdk_version" \
    "$(xcrun --sdk macosx --show-sdk-path)" "$native_libs"
printf 'int main(void) { return 0; }\n' > "$bundle/probe.c"
xbn_time 'Standalone SDK link probe' xcrun --sdk macosx cc "$bundle/probe.c" -Wl,-no_implicit_dylibs \
    -Xlinker -force_load -Xlinker "$runtime" $native_libs -o "$bundle/probe"
xbn_time 'Standalone bundle generation' python3 scripts/package-macos-bundle.py "$arch" "$MACOSX_DEPLOYMENT_TARGET" "$sdk_version" \
    "$bundle/probe" "$linker" "$llvm" "$runtime" "$bundle/data"

# The fixed linker input is also tracked by xbn/build.rs. Regenerate the SDK
# probe and payload on every build, preserving data only when bytes agree.
XBN_MACOS_BUNDLE="$target_dir/standalone-inputs/data"
export XBN_MACOS_BUNDLE
python3 scripts/build_cache.py "$bundle/data" "$XBN_MACOS_BUNDLE"

xbn_time 'Standalone compiler Cargo build' cargo rustc --locked --target-dir "$target_dir" --target "$host" --release -p xbn -- \
    -C strip=none \
    -C link-arg=-Xlinker -C link-arg=-sectcreate \
    -C link-arg=-Xlinker -C link-arg=__DATA_CONST \
    -C link-arg=-Xlinker -C link-arg=__xbn_bundle \
    -C link-arg=-Xlinker -C "link-arg=$XBN_MACOS_BUNDLE"
cp "$target_dir/$host/release/xbn" "$bundle/xbn"
codesign --force --sign - "$bundle/xbn"
codesign --verify --strict "$bundle/xbn"
mv -fh "$bundle/xbn" "$output_dir/xbn"
printf 'Built xbn: %s/xbn\n' "$output_dir"
