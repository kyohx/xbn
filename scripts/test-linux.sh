#!/bin/sh
set -eu

# compose.yaml mounts the checkout at /source and runs in disposable /work.

. /source/scripts/ci-timing.sh

prepare() {
    uname -sm
    case "$(uname -sm):$XBN_TEST_ARCH" in
        "Linux aarch64:arm64"|"Linux x86_64:amd64") ;;
        *) printf 'Unexpected architecture for linux/%s\n' "$XBN_TEST_ARCH" >&2; exit 1 ;;
    esac
    rustc --version
    # Do not preserve source mtimes: restored Cargo fingerprints must see fresh
    # workspace sources, even when a checkout is older than the cached build.
    cp -R /source/.github /source/Cargo.toml /source/Cargo.lock /source/rust-toolchain.toml /source/compose.yaml /source/crates /source/examples /source/scripts /source/tests .
    # The SDK is a workspace member, but other tools have independent builds.
    mkdir -p tools
    cp -R /source/tools/xbn-sdk tools/
    # ABI and semantic tests compare declarations with the reference itself.
    mkdir -p docs
    cp /source/docs/XBN-THREAD-SAFETY-REFERENCE.md docs/
}

prepare_distribution() {
    apt-get update -qq
    apt-get install -y -qq musl-tools
    host=$(rustc -vV | sed -n 's/^host: //p')
    rustup target add "${host%-gnu}-musl"
}

# These functions run in separate shells so a failed command cannot be hidden
# by the timing wrapper's exit-status capture.
case "${1:-}" in
    prepare) prepare; exit ;;
    prepare-distribution) prepare_distribution; exit ;;
esac

if [ "${RUSTC_WRAPPER:-}" = /usr/local/bin/sccache ]; then
    trap 'if [ -n "${XBN_CI_TIMINGS:-}" ]; then
        sccache --show-stats 2>&1 | tee "${XBN_CI_TIMINGS%/*}/sccache.txt" || true
    else
        sccache --show-stats || true
    fi
    sccache --stop-server >/dev/null || true' EXIT
fi

xbn_time 'Container preparation' sh /source/scripts/test-linux.sh prepare
xbn_time 'CI script regression tests' python3 tests/ci-scripts.py
xbn_time 'Local build script regression tests' python3 tests/local-build-test.py
xbn_time 'Restored Cargo build regression tests' python3 tests/standalone-cache-test.py
xbn_time 'Smoke runner regression tests' python3 tests/stdlib-runner-test.py
xbn_time 'Fuzz runner regression tests' python3 tests/fuzz-runner-test.py
xbn_time 'Rust workspace tests' cargo test --workspace --locked
xbn_time 'Smoke total (build and tests)' sh tests/linux-smoke.sh
xbn_time 'Distribution preparation' sh scripts/test-linux.sh prepare-distribution
if [ -n "${XBN_STANDALONE_TARGET_DIR:-}" ]; then
    CARGO_TARGET_DIR="$XBN_STANDALONE_TARGET_DIR" xbn_time 'Distribution build' python3 scripts/build-cached-standalone.py
else
    xbn_time 'Distribution build' sh scripts/build-linux-standalone.sh
fi
xbn_time 'Distribution verification' sh tests/linux-standalone.sh "${XBN_STANDALONE_TARGET_DIR:-target}/standalone/xbn"
host=$(rustc -vV | sed -n 's/^host: //p')
xbn_time 'Build SDK publisher' cargo build --locked -p xb-library-sdk-publisher --bin xbn-sdk-pack
xbn_time 'Native SDK distribution verification' python3 tests/library-sdk.py \
  "${XBN_STANDALONE_TARGET_DIR:-target}/standalone/xbn" "${CARGO_TARGET_DIR:-target}/debug/xbn-sdk-pack" "${host%-gnu}-musl" --no-tools
