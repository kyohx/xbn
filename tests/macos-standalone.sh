#!/bin/sh
set -eu

compiler=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
cd "$(dirname "$0")/.."
workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT
fixtures=tests/fixtures/smoke

mkdir "$workdir/isolated"
xbn="$workdir/isolated/xbn"
cp "$compiler" "$xbn"
codesign --verify --strict "$xbn"
standalone_build() {
    env PATH=/nonexistent SDKROOT=/nonexistent DEVELOPER_DIR=/nonexistent \
        XBN_RUNTIME=/nonexistent "$xbn" build "$@"
}

version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
test "$(env -u XBN_RUNTIME PATH=/nonexistent SDKROOT=/nonexistent DEVELOPER_DIR=/nonexistent \
    "$xbn" --version)" = "XBN v$version"

cp examples/hello.xbn "$workdir/hello.xbn"
standalone_build "$workdir/hello.xbn"
test "$("$workdir/hello")" = 30
codesign --verify --strict "$workdir/hello"
standalone_build --emit=obj "$workdir/hello.xbn" -o "$workdir/hello.o"
file "$workdir/hello.o" | grep -q 'Mach-O .* object'

standalone_build "$fixtures/m9/files-json.xbn" -o "$workdir/files and JSON"
printf '{"value":9007199254740993}\n' > "$workdir/document.json"
test "$("$workdir/files and JSON" "$workdir/document.json")" = 9007199254740993
codesign --verify --strict "$workdir/files and JSON"

# Exercise HTTP and the macOS trust store without changing its certificates.
(
    openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=localhost' \
        -keyout "$workdir/leaf.key" -out "$workdir/leaf.pem" > "$workdir/openssl.log" 2>&1
    python3 "$fixtures/m9/http-server.py" "$workdir/ports" "$workdir/leaf.pem" "$workdir/leaf.key" \
        > "$workdir/server.log" 2>&1 &
    server=$!
    trap 'kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true' EXIT
    waited=0
    until test -s "$workdir/ports"
    do
        if test "$waited" -ge 30 || ! kill -0 "$server" 2>/dev/null; then
            printf 'HTTP test server did not become ready.\n' >&2
            cat "$workdir/server.log" >&2
            exit 1
        fi
        sleep 1
        waited=$((waited + 1))
    done
    read -r http_port tls_port < "$workdir/ports"
    unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy
    cat > "$workdir/web-probe.xbn" <<'XBN'
import env
import http

func main()
    print(http.get(env.args()[0]).status)
    try
        http.get(env.args()[1])
    catch error: NetworkError
        print("untrusted")
    endtry
endfunc
XBN
    standalone_build "$workdir/web-probe.xbn"
    "$workdir/web-probe" "http://127.0.0.1:$http_port/empty" "https://localhost:$tls_port/empty" \
        > "$workdir/result"
    printf '200\nuntrusted\n' > "$workdir/expected"
    cmp "$workdir/expected" "$workdir/result"
)
sh tests/macos-library-system.sh "$compiler"
. ./tests/standalone-execution.sh
python=$(command -v python3)
env -u XBN_RUNTIME PATH=/nonexistent SDKROOT=/nonexistent DEVELOPER_DIR=/nonexistent \
    "$python" tests/thread-integration.py "$xbn" --standalone --shared-tcp
printf 'Standalone macOS build tests passed\n'
