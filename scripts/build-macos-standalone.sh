#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

case "$(uname -s):$(uname -m)" in
    Darwin:arm64) arch=arm64; host=aarch64-apple-darwin ;;
    Darwin:x86_64) arch=x86_64; host=x86_64-apple-darwin ;;
    *) printf 'This build requires an Apple Silicon or Intel Mac.\n' >&2; exit 1 ;;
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
output_dir="$target_dir/standalone"
mkdir -p "$output_dir"
bundle=$(mktemp -d "$output_dir/.macos-bundle.XXXXXXXX")
trap 'rm -rf "$bundle"' EXIT
runtime="$target_dir/$host/distribution-runtime/libxb_runtime.a"
runtime_build=$(cargo rustc --locked --target-dir "$target_dir" --target "$host" \
    --profile distribution-runtime -p xb-runtime -- --print native-static-libs 2>&1) || {
    printf '%s\n' "$runtime_build" >&2
    exit 1
}

# The probe resolves every runtime import at the intended deployment target.
# The compiler driver supplies libSystem itself.
native_libs=$(printf '%s\n' "$runtime_build" | sed -n 's/^note: native-static-libs: //p' |
    sed -E 's/(^| )-lSystem( |$)/ /')
printf 'int main(void) { return 0; }\n' > "$bundle/probe.c"
xcrun --sdk macosx cc "$bundle/probe.c" -Wl,-no_implicit_dylibs \
    -Xlinker -force_load -Xlinker "$runtime" $native_libs -o "$bundle/probe"
python3 scripts/package-macos-bundle.py "$arch" "$MACOSX_DEPLOYMENT_TARGET" "$sdk_version" \
    "$bundle/probe" "$linker" "$llvm" "$runtime" "$bundle/data"

cargo rustc --locked --target-dir "$target_dir" --target "$host" --release -p xbn -- \
    -C strip=none \
    -C link-arg=-Xlinker -C link-arg=-sectcreate \
    -C link-arg=-Xlinker -C link-arg=__DATA_CONST \
    -C link-arg=-Xlinker -C link-arg=__xbn_bundle \
    -C link-arg=-Xlinker -C "link-arg=$bundle/data"
cp "$target_dir/$host/release/xbn" "$bundle/xbn"
codesign --force --sign - "$bundle/xbn"
codesign --verify --strict "$bundle/xbn"
mv -fh "$bundle/xbn" "$output_dir/xbn"
printf 'Built xbn: %s/xbn\n' "$output_dir"
