m9="$fixtures/m9"

build "$m9/numeric-format.xbn"
"$workdir/program" > "$workdir/stdout"
cmp "$m9/numeric-format.out" "$workdir/stdout"

build "$m9/console.xbn"
printf '\r\nhello\r\nfinal' | "$workdir/program" > "$workdir/stdout"
printf 'prompt>\nhello\nfinal\nnull\nEOF\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/stdout"

build "$m9/console-invalid-utf8.xbn"
printf '\377\nvalid\n' | "$workdir/program" > "$workdir/stdout"
printf 'invalid UTF-8\nvalid\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/stdout"

build "$m9/files-process.xbn"
head -c 262144 /dev/zero > "$workdir/bulk"
timeout 15 "$workdir/program" "$workdir" "two words" > "$workdir/stdout"
cat > "$workdir/expected" <<'OUTPUT'
true two words
linux true
true
0 ab cde 0
closed alias
1
invalid file UTF-8
data.bin test.txt true true false
test.txt txt null null . / a/../b /b true
null
true
7 child-value:'; literal INPUT err
0 0
missing process
0 524288 262144
OUTPUT
cmp "$workdir/expected" "$workdir/stdout"

build "$m9/datetime-json-regex.xbn"
TZ=Asia/Tokyo "$workdir/program" > "$workdir/stdout"
cmp "$m9/datetime-json-regex.out" "$workdir/stdout"

build "$m9/datetime-dst.xbn"
TZ=America/New_York "$workdir/program" > "$workdir/stdout"
printf 'missing local time\nambiguous local time\n2026-03-08 13:00 86400.0\n18000.0 0.0\n2025 12 31 2025 12 31\n2026 1 1\n21:30 21:30 02:30\n02:30\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/stdout"

build "$m9/net-loopback.xbn"
timeout 10 "$workdir/program" > "$workdir/stdout"
cmp "$m9/net-loopback.out" "$workdir/stdout"

build "$m9/local/local-import.xbn"
test "$("$workdir/program")" = 'local path linux'

for fixture in invalid-format invalid-format-dynamic
do
    status=0
    "$xbn" build --emit=obj "$m9/$fixture.xbn"         -o "$workdir/invalid-format.o" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    test ! -e "$workdir/invalid-format.o"
    case "$fixture" in
        invalid-format) grep -q '書式.*は int に使用できません' "$workdir/stderr" ;;
        *) grep -q '定数' "$workdir/stderr" ;;
    esac
done

check_http() (
    set -eu
    tls="$workdir/tls"
    mkdir "$tls"
    openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj '/CN=XBN Test CA'         -keyout "$tls/ca.key" -out "$tls/ca.pem" > "$tls/openssl.log" 2>&1
    openssl req -newkey rsa:2048 -nodes -subj '/CN=localhost'         -keyout "$tls/leaf.key" -out "$tls/leaf.csr" >> "$tls/openssl.log" 2>&1
    printf 'subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n' > "$tls/extensions"
    openssl x509 -req -in "$tls/leaf.csr" -CA "$tls/ca.pem" -CAkey "$tls/ca.key" -CAcreateserial         -days 2 -extfile "$tls/extensions" -out "$tls/leaf.pem" >> "$tls/openssl.log" 2>&1
    python3 "$m9/http-server.py" "$tls/ports" "$tls/leaf.pem" "$tls/leaf.key" > "$tls/server.log" 2>&1 &
    server=$!
    trap 'kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true' EXIT
    for attempt in 1 2 3 4 5 6 7 8 9 10
    do
        test -s "$tls/ports" && break
        sleep 0.1
    done
    if ! read -r http_port tls_port < "$tls/ports"; then
        cat "$tls/server.log" >&2
        exit 1
    fi
    unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy SSL_CERT_FILE SSL_CERT_DIR
    build "$m9/http-untrusted.xbn"
    test "$(timeout 10 "$workdir/program" "https://localhost:$tls_port/empty")" = untrusted
    test "$(SSL_CERT_FILE="$tls/ca.pem" timeout 10 "$workdir/program" "https://127.0.0.1:$tls_port/empty")" = untrusted
    build "$m9/http-client.xbn"
    SSL_CERT_FILE="$tls/ca.pem" timeout 15 "$workdir/program" "http://127.0.0.1:$http_port"         "https://localhost:$tls_port" > "$workdir/stdout"
    cmp "$m9/http-client.out" "$workdir/stdout"
    SSL_CERT_FILE="$tls/ca.pem" python3 tests/stdlib-smoke.py --xbn "$xbn" \
        --tls-cert "$tls/leaf.pem" --tls-key "$tls/leaf.key"
)

check_http
printf 'M9 standard library smoke tests passed\n'
