# Sourced by smoke.sh.
xbn="$workdir/target/release/xbn"
suite="$workdir/runner-suite"
mkdir -p "$suite/nested" "$suite/empty"
test "$("$xbn" --version)" = 'XBN v0.1.18'

cat > "$suite/test_state.xbn" <<'XBN'
import env
import test

let state = 0

func test_a()
    state = 1
    test.assert_equal(len(env.args()), 0)
    test.assert_equal(env.get("XBN_TEST_FUNCTION"), null)
endfunc

func test_b()
    test.assert_equal(state, 0)
endfunc

func helper()
    test.assert(false)
endfunc

func main()
    test.assert(false)
endfunc
XBN

cat > "$suite/nested/test_state.xbn" <<'XBN'
import test
import support

func test_import() -> string
    test.assert_equal(support.value(20), 42)
    return "ignored"
endfunc
XBN

cat > "$suite/nested/support.xbn" <<'XBN'
pub func value(n: int) -> int
    return n + 22
endfunc

func test_not_discovered()
    throw Error("an imported helper is not a test file")
endfunc
XBN

printf 'intentionally invalid XBN\n' > "$suite/nested/not_a_test.xbn"
ln -s "$suite" "$suite/nested/loop"
"$xbn" test "$suite" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
grep -Fxq 'collected 3 items' "$workdir/stdout"
grep -Fxq "$suite/nested/test_state.xbn . [ 33%]" "$workdir/stdout"
grep -Fxq "$suite/test_state.xbn .. [100%]" "$workdir/stdout"
grep -Fxq '3 passed, 0 failed, 0 errors' "$workdir/stdout"
(cd "$suite" && "$xbn" test > "$workdir/stdout" 2> "$workdir/stderr")
grep -Fxq '3 passed, 0 failed, 0 errors' "$workdir/stdout"

check_xbn_test "$suite/nested/test_state.xbn"

"$xbn" test --quiet "$suite/nested/test_state.xbn" > "$workdir/stdout" 2> "$workdir/stderr"
printf '1 passed, 0 failed, 0 errors\n' | cmp - "$workdir/stdout"
test ! -s "$workdir/stderr"
(cd "$suite" && "$xbn" test --quiet > "$workdir/stdout" 2> "$workdir/stderr")
printf '3 passed, 0 failed, 0 errors\n' | cmp - "$workdir/stdout"
test ! -s "$workdir/stderr"

cat > "$suite/test_failure.xbn" <<'XBN'
import system
import test

func test_assertion_failure()
    print("captured output")
    test.assert(false, "sample assertion")
endfunc

func test_nonzero_exit()
    system.exit(19)
endfunc

func test_continues()
    test.assert(true)
endfunc
XBN

cat > "$suite/test_invalid.xbn" <<'XBN'
func test_invalid(value: int)
endfunc
XBN

status=0
"$xbn" test "$suite" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
grep -Fxq 'collected 6 items / 1 collection errors' "$workdir/stdout"
grep -Fxq "$suite/test_failure.xbn FF. [ 57%]" "$workdir/stdout"
grep -Fxq "$suite/test_invalid.xbn E [ 71%]" "$workdir/stdout"
grep -Fq "FAIL $suite/test_failure.xbn::test_assertion_failure" "$workdir/stderr"
grep -Fq "FAIL $suite/test_failure.xbn::test_nonzero_exit" "$workdir/stderr"
grep -Fxq '4 passed, 2 failed, 1 errors' "$workdir/stdout"
grep -Fq 'AssertionError: sample assertion' "$workdir/stderr"
grep -Fq "$suite/test_failure.xbn:6:5" "$workdir/stderr"
grep -Fxq 'captured output' "$workdir/stderr"
grep -Fq "$suite/test_invalid.xbn:1:6" "$workdir/stderr"

cp "$workdir/stderr" "$workdir/expected"
status=0
"$xbn" test "$suite" --quiet > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
printf '4 passed, 2 failed, 1 errors\n' | cmp - "$workdir/stdout"
cmp "$workdir/expected" "$workdir/stderr"

status=0
"$xbn" test "$suite/empty" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
grep -Fq 'テスト関数が見つかりません' "$workdir/stderr"

status=0
"$xbn" test "$suite/nested/not_a_test.xbn" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
grep -Fq 'test_*.xbn' "$workdir/stderr"

printf 'XBN test runner smoke tests passed\n'
