# Sourced by smoke.sh.

check_language_output() {
    build "$fixtures/m8/$1"
    status=0
    "$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq "${2:-0}"
    test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; return 1; }
    cmp - "$workdir/stdout"
}

check_language_output optional.xbn <<'OUTPUT'
0 false null
0 false 0
1 4
2
true true
fallback
true true
true false
0
7 8
1
10
OUTPUT

check_xbn_test "$fixtures/m8/test_generics.xbn"

check_xbn_test "$fixtures/m8/test_semantic_refactor.xbn"

check_xbn_test "$fixtures/m8/test_type_runtime_structure.xbn"

check_xbn_test "$fixtures/m8/struct-defaults/test_struct_defaults.xbn"

check_xbn_test "$fixtures/m8/generic-modules/test_generic_modules.xbn"

check_xbn_test "$fixtures/m8/interfaces/test_contracts.xbn" 2

check_xbn_test "$fixtures/m8/interfaces/test_closeable.xbn"

check_xbn_test "$fixtures/m8/interfaces/test_generic_contracts.xbn" 2

check_xbn_test "$fixtures/m8/interfaces/test_context_manager.xbn" 4

check_xbn_test "$fixtures/m8/shared-struct/test_shared_struct.xbn" 3

build examples/logged-file.xbn
mkdir -p "$workdir/logged-example"
(cd "$workdir/logged-example" && "$workdir/program") > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf 'closed: log.txt\ntrue\n' | cmp - "$workdir/stdout"
printf 'hello' | cmp - "$workdir/logged-example/log.txt"

# Methods update only the selected department, including the overload and default argument.
build examples/receiver-totals.xbn
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '1500 700\n1\n1650\n723\n' | cmp - "$workdir/stdout"

build examples/shipping-labels.xbn
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '商品: 本\n宛先: 東京\n' | cmp - "$workdir/stdout"

build examples/generic-sink.xbn
"$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stderr"
printf '7\n8\n0\n' | cmp - "$workdir/stdout"

# Optimizing code generation must preserve floating-point and side-effect semantics.
check_language_output optimization-observability.xbn <<'OUTPUT'
true true
true
true true true true
true true
2 1 2
3 4
9 17
OUTPUT

check_language_output exceptions.xbn <<'OUTPUT'
index
index done
overflow
first
middle
second
outer done
inner
outer
saved
replaced
exception replaced
during finally
original preserved
inside
leave
OUTPUT

check_language_output exit.xbn 23 <<'OUTPUT'
inner
outer
OUTPUT

build "$fixtures/m8/with.xbn"
printf 'with test\n' > "$workdir/with-input"
status=0
"$workdir/program" "$workdir/with-input" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 23
test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; exit 1; }
test "$(cat "$workdir/stdout")" = 'closed on exit'

build "$fixtures/m8/stream.xbn"
printf 'ABCDEFGHIJ' > "$workdir/stream-input"
status=0
"$workdir/program" "$workdir/stream-input" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 23
test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; exit 1; }
printf 'lazy file error\ncleanup error\nclosed on exit\n' > "$workdir/expected"
cmp "$workdir/expected" "$workdir/stdout"

check_language_output exit-replaced.xbn <<'OUTPUT'
recovered
range checked
OUTPUT

check_runtime_failure "$fixtures/m8/trace/main.xbn" '実行時エラー: FileError: M8 sample'
cat > "$workdir/expected" <<OUTPUT
実行時エラー: FileError: M8 sample
  発生位置: $fixtures/m8/trace/library.xbn:3:11
  呼び出し位置: $fixtures/m8/trace/main.xbn:4:5
OUTPUT
cmp "$workdir/expected" "$workdir/stderr"

check_compile_failure "$fixtures/m8/invalid-optional.xbn" "$fixtures/m8/invalid-optional.xbn:6:15:" 'int'
check_compile_failure "$fixtures/m8/invalid-generic.xbn" "$fixtures/m8/invalid-generic.xbn:6:21:" '型引数の推論'
check_compile_failure "$fixtures/m8/invalid-finally.xbn" "$fixtures/m8/invalid-finally.xbn:7:13:" 'finally'

printf 'M8 optional, generic and exception smoke tests passed\n'
