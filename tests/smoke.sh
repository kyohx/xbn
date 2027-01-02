#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
workdir=$(mktemp -d)
smoke_phase=
finish_smoke() {
    smoke_status=$?
    trap - EXIT
    # Keep sourced tests under set -e. Record the active phase even if a
    # command exits before the normal success record below.
    if [ -n "$smoke_phase" ]; then
        xbn_record_timing "$smoke_phase" "$smoke_started" "$smoke_status" || true
    fi
    rm -rf "$workdir" || true
    exit "$smoke_status"
}
trap finish_smoke EXIT
smoke_target="$workdir/target"
# A caller may retain just Cargo's build output; all test files stay temporary.
if [ -n "${XBN_SMOKE_TARGET_DIR:-}" ]; then
    mkdir -p "$XBN_SMOKE_TARGET_DIR"
    smoke_target=$(cd "$XBN_SMOKE_TARGET_DIR" && pwd)
    ln -s "$smoke_target" "$workdir/target"
fi
. ./scripts/ci-timing.sh
fixtures=tests/fixtures/smoke
xbn="$workdir/target/release/xbn"

# Keep C dependencies and the final link on Rust's deployment target.
if [ "$(uname -s)" = Darwin ]; then
    deployment_target=$(rustc --print deployment-target)
    export MACOSX_DEPLOYMENT_TARGET="${deployment_target#MACOSX_DEPLOYMENT_TARGET=}"
fi

xbn_time 'Smoke compiler build' cargo build --locked --target-dir "$smoke_target" -p xbn --release

smoke_phase='Smoke check tests'
smoke_started=$(date +%s)
. ./tests/check-smoke.sh
xbn_record_timing "$smoke_phase" "$smoke_started" 0

smoke_phase='Smoke runtime build'
smoke_started=$(date +%s)
runtime_build=$(cargo rustc --locked --target-dir "$smoke_target" -p xb-runtime --features track-allocations --release -- --print native-static-libs 2>&1) || {
    smoke_status=$?
    printf '%s\n' "$runtime_build" >&2
    exit "$smoke_status"
}
xbn_record_timing "$smoke_phase" "$smoke_started" 0
smoke_phase=
native_libs=$(printf '%s\n' "$runtime_build" | sed -n 's/^note: native-static-libs: //p')
# Match the development CLI on each platform.
if [ "$(uname -s)" = Linux ]; then
    native_libs="-Wl,--gc-sections $native_libs"
elif [ "$(uname -s)" = Darwin ]; then
    native_libs=$(printf '%s\n' "$native_libs" | sed -E 's/(^| )-lSystem( |$)/ /')
fi

smoke_phase='Smoke execution tests'
smoke_started=$(date +%s)

build() {
    "$workdir/target/release/xbn" build --emit=obj "$1" -o "$workdir/program.o"
    # rustc reports a space-separated list of linker flags.
    cc "$workdir/program.o" "$workdir/target/release/libxb_runtime.a" $native_libs -o "$workdir/program"
}

check_no_output() {
    build "$1"
    "$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || {
        cat "$workdir/stderr" >&2
        return 1
    }
    test ! -s "$workdir/stdout"
    test ! -s "$workdir/stderr"
}

# Signed limits must use the original evaluation and exception order.
build "$fixtures/m4/overflow-ranges.xbn"
"$workdir/program" > "$workdir/stdout"
printf '22 0\n21 0\n-8 0\nzero step\nindex first\nmultiply\nfinally\nnegate\n' | cmp - "$workdir/stdout"

check_xbn_test() {
    "$workdir/target/release/xbn" test "$1" > "$workdir/stdout" 2> "$workdir/stderr" || {
        cat "$workdir/stdout" "$workdir/stderr" >&2
        return 1
    }
    test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; return 1; }
    grep -qx "${2:-1} passed, 0 failed, 0 errors" "$workdir/stdout"
}

check_runtime_diagnostic() {
    test "$(sed -n '1p' "$workdir/stderr")" = "$1"
    test -z "$(awk 'NR > 1 && !/^  (例外型|発生位置|呼び出し位置): /' "$workdir/stderr")"
}

printf 'func main ( )\n\tprint(10+20)\nendfunc\n' > "$workdir/format.xbn"
"$workdir/target/release/xbn" fmt "$workdir/format.xbn"
printf 'func main()\n    print(10 + 20)\nendfunc\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/format.xbn"
build "$workdir/format.xbn"
test "$("$workdir/program")" = 30

printf 'func main()\nprint(\n' > "$workdir/invalid-format.xbn"
cp "$workdir/invalid-format.xbn" "$workdir/expected"
status=0
"$workdir/target/release/xbn" fmt "$workdir/invalid-format.xbn" \
    2> "$workdir/stderr" || status=$?
test "$status" -eq 1
test -s "$workdir/stderr"
cmp "$workdir/expected" "$workdir/invalid-format.xbn"

# A conversion error identifies the failing item, not merely the enclosing array.
build "$fixtures/m9/typed-json/main.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
cmp "$fixtures/m9/typed-json/expected.out" "$workdir/stdout"
test ! -s "$workdir/stderr"
for invalid in '{"name":"A"}' '{"name":"A","age":null}' '{"name":"A","age":"3"}'; do
    status=0
    "$workdir/program" '{"active":true,"users":[{"name":"A","age":1},{"name":"B","age":2},'"$invalid"']}' \
        > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    check_runtime_diagnostic '実行時エラー: ValueError: $.users[2].age: expected int'
done

build examples/hello.xbn
"$workdir/program" > "$workdir/stdout"
printf '30\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/stdout"

build "$fixtures/m4/overflow.xbn"
status=0
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
printf '7\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/stdout"
check_runtime_diagnostic '実行時エラー: int の加算がオーバーフローしました'
printf 'Native smoke tests passed\n'

. ./tests/run-smoke.sh

build "$fixtures/m5/control-flow.xbn"
"$workdir/program" > "$workdir/stdout"
cat > "$workdir/expected" <<'OUTPUT'
10
20
1
2
1
2
22
3
2
1
4
6
8
9223372036854775806
-9223372036854775807
9223372036854775807
-9223372036854775808
0
-9223372036854775808
23
22
40
41
42
OUTPUT
cmp "$workdir/expected" "$workdir/stdout"

check_runtime_failure() {
    build "$1"
    status=0
    "$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    if test "$#" -eq 3; then
        printf '%s\n' "$3" > "$workdir/expected"
        cmp "$workdir/expected" "$workdir/stdout"
    else
        test ! -s "$workdir/stdout"
    fi
    check_runtime_diagnostic "$2"
}

check_runtime_failure "$fixtures/m5/zero-step.xbn" '実行時エラー: ValueError: for の増分に 0 は指定できません'

check_runtime_failure "$fixtures/m5/negation.xbn" '実行時エラー: int の単項マイナスがオーバーフローしました'

status=0
"$workdir/target/release/xbn" build --emit=obj "$fixtures/m5/invalid-condition.xbn" \
    -o "$workdir/invalid.o" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
test ! -e "$workdir/invalid.o"
grep -Fq "$fixtures/m5/invalid-condition.xbn:3:8: エラー: "'型が一致しません。必要な型は `bool`、実際の型は `int` です' "$workdir/stderr"
grep -Fxq '  3 |     if 1 then' "$workdir/stderr"

printf 'M5 control-flow smoke tests passed\n'

check_xbn_test "$fixtures/m5/test_elseif.xbn"
build examples/elseif.xbn
test "$("$workdir/program")" = B
build "$fixtures/m5/elseif-exit.xbn"
status=0
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 23
test ! -s "$workdir/stderr"
test "$(cat "$workdir/stdout")" = cleanup

# Generate enough sibling branches to exceed both depth limits if lowered as
# recursive if/else nodes. Compile and execute the last branch.
{
    printf 'func main()\nlet value = 300\nif value == 0 then\nprint(0)\n'
    branch=1
    while [ "$branch" -le 300 ]; do
        printf 'elseif value == %s then\nprint(%s)\n' "$branch" "$branch"
        branch=$((branch + 1))
    done
    printf 'else\nprint(-1)\nendif\nendfunc\n'
} > "$workdir/long-elseif.xbn"
build "$workdir/long-elseif.xbn"
test "$("$workdir/program")" = 300
printf 'Elseif smoke tests passed\n'

check_xbn_test "$fixtures/m5/test_continue.xbn"
check_xbn_test "$fixtures/m5/test_int_switch.xbn"
build examples/continue.xbn
"$workdir/program" > "$workdir/stdout"
printf '1\n3\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/stdout"
build "$fixtures/m5/continue-cleanup.xbn"
printf 'continue cleanup\n' > "$workdir/continue-input"
"$workdir/program" "$workdir/continue-input" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stdout"
test ! -s "$workdir/stderr"
printf 'Continue smoke tests passed\n'

. ./tests/linux-functions.sh

. ./tests/imports-smoke.sh

. ./tests/linux-collections.sh

. ./tests/gc-smoke.sh

. ./tests/linux-language.sh

check_xbn_test "$fixtures/m9/test_integer_arithmetic.xbn"
check_xbn_test "$fixtures/m9/test_http_options.xbn"
check_xbn_test "$fixtures/m9/test_string_operations.xbn" 3
check_xbn_test "$fixtures/m9/test_math.xbn" 5
check_xbn_test "$fixtures/m9/test_regex_matches.xbn" 4
check_xbn_test "$fixtures/m9/test_system_sleep.xbn" 3
check_xbn_test "$fixtures/m9/test_base64.xbn" 4
check_xbn_test "$fixtures/m9/test_url.xbn" 4
TZ=UTC check_xbn_test "$fixtures/m9/test_rfc3339.xbn"
TZ=Asia/Tokyo check_xbn_test "$fixtures/m9/test_rfc3339.xbn"

build "$fixtures/m9/files-json.xbn"
printf '{"value":9007199254740993}\n' > "$workdir/document.json"
test "$("$workdir/program" "$workdir/document.json")" = 9007199254740993

if [ "$(uname -s)" = Linux ]; then
    . ./tests/linux-stdlib.sh
fi

. ./tests/linux-test-module.sh
. ./tests/runner-smoke.sh

# Worker/channel coverage on every development compiler. The local macOS
# smoke does not open network listeners outside its dedicated CI tests.
if [ "$(uname -s)" = Linux ]; then
    python3 tests/thread-integration.py "$xbn" --network \
        --native-runtime "$workdir/target/release/libxb_runtime.a" --native-libs="$native_libs"
else
    python3 tests/thread-integration.py "$xbn" \
        --native-runtime "$workdir/target/release/libxb_runtime.a" --native-libs="$native_libs"
fi

python3 tests/examples-smoke.py "$xbn" \
    --native-runtime "$workdir/target/release/libxb_runtime.a" --native-libs="$native_libs"
