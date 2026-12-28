# Sourced by smoke.sh after building the compiler and runtime.

# Nested calls use the caller's latest bindings, not same-named parameters.
build "$fixtures/m6/nested.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '200 999' '300 888' '1 2 2' '2 1' 'generic 7' 'nested' 'finally' '41 ok' 'owned' '1' | cmp - "$workdir/stdout"

# Unselected overloads and already evaluated defaults do not keep resources alive.
build "$fixtures/m6/nested-lifetime.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' 'true 0 false' 'true 1 true' 'false 0 true' | cmp - "$workdir/stdout"

build "$fixtures/m6/modules/functions.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
cat > "$workdir/expected" <<'OUTPUT'
10
11
12
13
30
6
5
44
1
11
12
24
2
3
4
9
9
7
42
77
8
9
6
11
55
61
62
2
3
4
9
42
7
OUTPUT
cmp "$workdir/expected" "$workdir/stdout"

check_runtime_failure "$fixtures/m6/call-failure.xbn" '実行時エラー: int の加算がオーバーフローしました'
check_runtime_failure "$fixtures/m6/default-failure.xbn" \
    '実行時エラー: int の加算がオーバーフローしました' 7

for access in read write; do
    check_runtime_failure "$fixtures/m6/uninitialized-$access.xbn" \
        '実行時エラー: ValueError: モジュール変数が初期化されていません'
done

check_compile_failure() {
    status=0
    "$workdir/target/release/xbn" build --emit=obj "$1" -o "$workdir/rejected.o" \
        > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    test ! -e "$workdir/rejected.o"
    case "$(cat "$workdir/stderr")" in
        "$2"*"$3"*) ;;
        *) cat "$workdir/stderr" >&2; return 1 ;;
    esac
}

check_compile_failure "$fixtures/m6/modules/private.xbn" "$fixtures/m6/modules/private.xbn:4:18:" '公開されていない'

check_compile_failure "$fixtures/m6/invalid-import/main.xbn" "$fixtures/m6/invalid-import/broken.xbn:3:12:" '使用できない文字'

# A symlink proves the module is identified by the source file rather than the spelling.
cycle_dir="$workdir/cyclic-import"
cp -R "$fixtures/m6/cyclic-import" "$cycle_dir"
ln -s main.xbn "$cycle_dir/bad_import.xbn"
check_compile_failure "$cycle_dir/main.xbn" "$cycle_dir/broken.xbn:2:9:" '循環する import'
check_compile_failure "$fixtures/m6/missing.xbn" "$fixtures/m6/missing.xbn:2:9:" 'unknown.xbn'

# Exercise both the import path and another filename for the same file.
protected_dir="$workdir/protected-sources"
cp -R "$fixtures/m6/modules" "$protected_dir"
ln "$protected_dir/shared.xbn" "$protected_dir/shared.o"
for output in "$protected_dir/shared.xbn" "$protected_dir/shared.o"; do
    status=0
    "$workdir/target/release/xbn" build --emit=obj "$protected_dir/functions.xbn" -o "$output" \
        > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    test "$(cat "$workdir/stderr")" = '入力と出力には異なるファイルを指定してください'
    cmp "$fixtures/m6/modules/shared.xbn" "$protected_dir/shared.xbn"
    cmp "$fixtures/m6/modules/shared.xbn" "$output"
done

# The tracking runtime reports nonzero live handles on stderr at termination.
build "$fixtures/methods/overloads.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '12' '13 13' '1 0 1' '1 7 10 47' 'inner outer 21' '7 7 2 90' | cmp - "$workdir/stdout"

build "$fixtures/methods/main.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '323 1' 'true false' '3 2 8' '9 10 9' '4' | cmp - "$workdir/stdout"

build "$fixtures/methods/places.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '13 12 70' '26 123 80' '32 100' '8910' '72 10' '70 9' '7 9' '5 6 4' '5 7' '109 100' '7 4' '8 4' '71 70' '4' '82' '71' '123' | cmp - "$workdir/stdout"

build "$fixtures/methods/properties.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '11 1' '12 2' '12' '5 6 5' '6 5' '6 6' '13 12' '6 5 11' '3 13' '2 8' '1 8' '1 8' | cmp - "$workdir/stdout"

build "$fixtures/methods/private-members.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
cat <<'EXPECTED' | cmp - "$workdir/stdout"
111 74 16 16
Ticket {title: "morning", limit: 15}
Parcel {value: [Ticket {title: "morning", limit: 15}, null]}
Envelope {visible: 9}
Redacted {}
38
23
EXPECTED
check_compile_failure "$fixtures/methods/private-denied.xbn" "$fixtures/methods/private-denied.xbn:6:13:" '非公開メンバー'

build examples/product.xbn
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '1200 1200\n' | cmp - "$workdir/stdout"

build "$fixtures/methods/constructors.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '12345 3 12' '{"height":20,"width":30}' '8 9 8 start!' '34' | cmp - "$workdir/stdout"

build examples/readings.xbn
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '21 測定中' | cmp - "$workdir/stdout"

build "$fixtures/methods/generic.xbn"
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '%s\n' '4 5 4' 'after after 5' '6 8 8' | cmp - "$workdir/stdout"

build "$fixtures/methods/exit.xbn"
status=0
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 23
test ! -s "$workdir/stderr"
printf '%s\n' '3 7' | cmp - "$workdir/stdout"

printf 'M6 function and module smoke tests passed\n'
