#!/bin/sh
# Test publisher-only SDK use and SDK-free consumption of a real system API.
set -eu

repo=$(cd "$(dirname "$0")/.." && pwd)
compiler=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
case "$(uname -sm)" in "Darwin arm64") ;; *) echo 'requires Apple Silicon' >&2; exit 1;; esac

target=aarch64-apple-darwin
fixture=$repo/tests/fixtures/library-sdk/apple_clock
mkdir -p "$tmp/app" "$tmp/metadata"
# XBN's runtime symbols are shared, not linked into the library.
XBN_SDK_METADATA_DIR=$tmp/metadata cargo build --manifest-path "$fixture/Cargo.toml" \
    --target "$target" --release --target-dir "$tmp/author"
archive=$tmp/author/$target/release/libfixture_apple_clock.a
# Resolve the new OS symbol against the native SDK, using the exact direct
# API reference in the publisher archive as a control (the compiler has no SDK).
nm -u "$archive" 2>/dev/null | grep -Fx '_CFAbsoluteTimeGetCurrent' >/dev/null
cat > "$tmp/probe.c" <<'C'
extern double CFAbsoluteTimeGetCurrent(void);
int main(void) { return CFAbsoluteTimeGetCurrent() > 0.0 ? 0 : 1; }
C
xcrun --sdk macosx cc "$tmp/probe.c" -framework CoreFoundation -o "$tmp/probe"
python3 "$repo/scripts/macos-library-imports.py" "$tmp/probe" _CFAbsoluteTimeGetCurrent > "$tmp/system.json"
if python3 "$repo/scripts/macos-library-imports.py" "$tmp/probe" _XbnMissingClock > /dev/null 2>&1; then
    echo 'publisher accepted an unresolved OS import' >&2; exit 1
fi
cargo build --locked --manifest-path "$repo/Cargo.toml" -p xb-library-sdk --features publisher --bin xbn-sdk-pack --target-dir "$tmp/tools"
pack=$tmp/tools/debug/xbn-sdk-pack
api=$tmp/metadata/apple_clock.api.json
# A legacy iOS deployment command must not be mistaken for macOS simply
# because both objects have the same ARM64 CPU. Keep a modern iOS control.
printf '%s\n' 'int platform_probe(void) {return 1;}' > "$tmp/platform.c"
for apple in arm64-apple-ios10.0 arm64-apple-ios13.0; do
    xcrun --sdk macosx clang -target "$apple" -c "$tmp/platform.c" -o "$tmp/platform.o"
    /usr/bin/ar rcs "$tmp/platform.a" "$tmp/platform.o"
    if "$pack" apple_clock 0.1.0 "$api" "$tmp/wrong-platform.xbn.lib" "$target=$tmp/platform.a" 2>"$tmp/diagnostic"; then exit 1; fi
    grep -F 'wrong Mach-O platform' "$tmp/diagnostic" >/dev/null
done
lib=$tmp/app/apple_clock.xbn.lib
cat > "$tmp/app/xbn.toml" <<'TOML'
[dependencies]
apple_clock = "apple_clock.xbn.lib"
TOML
cat > "$tmp/app/main.xbn" <<'XBN'
import apple_clock
func main()
    print(apple_clock.available())
endfunc
XBN
build() {
    env SDKROOT=/nonexistent DEVELOPER_DIR=/nonexistent PATH=/nonexistent XBN_RUNTIME=/nonexistent \
        "$compiler" build "$tmp/app/main.xbn" -o "$tmp/app/program"
}
"$pack" apple_clock 0.1.0 "$api" "$lib" "$target=$archive"
if build 2>"$tmp/diagnostic"; then
    echo 'missing system declaration unexpectedly linked' >&2; exit 1
fi
grep -q 'undefined symbol: _CFAbsoluteTimeGetCurrent' "$tmp/diagnostic"
"$pack" apple_clock 0.1.0 "$api" "$lib" --system-imports "$tmp/system.json" "$target=$archive"
build
mv "$lib" "$tmp/removed-package"
test "$("$tmp/app/program")" = true
otool -L "$tmp/app/program" | grep '/System/Library/Frameworks/CoreFoundation.framework/' >/dev/null
echo 'macOS external library system API passed (without SDK or package at run time)'
# Two publishers may use std entry points that the compiler runtime does not call.
python3 "$repo/tests/library-sdk.py" "$compiler" "$pack" "$target" --no-tools
