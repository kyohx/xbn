# Sourced by linux-smoke.sh.
suite="$fixtures/test-module"

check_no_output "$suite/success.xbn"

build "$suite/failures.xbn"
check_assertion_failure() {
    status=0
    "$workdir/program" "$1" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    test ! -s "$workdir/stdout"
    check_runtime_diagnostic "実行時エラー: AssertionError: $2"
    grep -Fqx "  発生位置: $suite/failures.xbn:$3:13" "$workdir/stderr"
}

check_assertion_failure default 'アサーションに失敗しました' 15
check_assertion_failure null 'アサーションに失敗しました' 17
check_assertion_failure empty '' 19
check_assertion_failure custom 'custom failure' 21
check_assertion_failure values 'compare（実際値: "a\nb"、期待値: ""）' 25
check_assertion_failure numbers '値が一致しません（実際値: 2、期待値: 3.0）' 27
check_assertion_failure missing '期待した例外が送出されませんでした（期待した例外型: ValueError、実際: 例外なし）' 29
check_assertion_failure mismatch '期待した例外型: ValueError、実際: FileError' 31

build "$suite/exit.xbn"
status=0
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 19
test ! -s "$workdir/stderr"
printf 'callback cleanup\ncaller cleanup\n' | cmp - "$workdir/stdout"

build "$suite/local/main.xbn"
test "$("$workdir/program")" = 42

check_compile_failure "$suite/invalid-condition.xbn" "$suite/invalid-condition.xbn:4:" 'bool'
check_compile_failure "$suite/invalid-equal.xbn" "$suite/invalid-equal.xbn:4:" '比較できません'
check_compile_failure "$suite/invalid-type-argument.xbn" "$suite/invalid-type-argument.xbn:6:" '標準例外型'
check_compile_failure "$suite/invalid-action.xbn" "$suite/invalid-action.xbn:8:" 'func()'

printf 'v0.1.2 test module smoke tests passed\n'
