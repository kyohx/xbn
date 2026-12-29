# Sourced by the standalone smoke tests.
standalone_tmp="$workdir/standalone-execution"
mkdir "$standalone_tmp"

standalone_execute() {
    env -u XBN_RUNTIME PATH=/nonexistent SDKROOT=/nonexistent DEVELOPER_DIR=/nonexistent \
        TMPDIR="$standalone_tmp" "$xbn" "$@"
}

cat > "$workdir/arguments.xbn" <<'XBN'
import env
import system

func main()
    print(env.args()[0], input())
    system.exit(19)
endfunc
XBN

status=0
printf 'stdin\n' | standalone_execute run "$workdir/arguments.xbn" -- "two words" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 19
printf 'two words stdin\n' | cmp - "$workdir/stdout"
test ! -s "$workdir/stderr"
test -z "$(ls -A "$standalone_tmp")"

printf 'ABCDEFGHIJ' > "$workdir/stream-input"
status=0
standalone_execute run "$fixtures/m8/stream.xbn" -- "$workdir/stream-input" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 23
printf 'lazy file error\ncleanup error\nclosed on exit\n' | cmp - "$workdir/stdout"
test ! -s "$workdir/stderr"
test -z "$(ls -A "$standalone_tmp")"

standalone_execute test --quiet "$fixtures" > "$workdir/stdout" 2> "$workdir/stderr"
awk '
    NR != 1 || $0 !~ /^[1-9][0-9]* passed, 0 failed, 0 errors$/ { exit 1 }
    END { if (NR != 1) exit 1 }
' "$workdir/stdout"
test ! -s "$workdir/stderr"
test -z "$(ls -A "$standalone_tmp")"

. ./tests/library-smoke.sh
