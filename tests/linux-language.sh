# Sourced by linux-smoke.sh.

check_language_output() {
    build "$fixtures/m8/$1"
    status=0
    "$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq "${2:-0}"
    test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; return 1; }
    cmp - "$workdir/stdout"
}

check_language_output optional.xb <<'OUTPUT'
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

check_no_output "$fixtures/m8/generics.xb"

check_no_output "$fixtures/m8/generic-modules/main.xb"

check_language_output exceptions.xb <<'OUTPUT'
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

check_language_output exit.xb 23 <<'OUTPUT'
inner
outer
OUTPUT

check_language_output exit-replaced.xb <<'OUTPUT'
recovered
range checked
OUTPUT

check_runtime_failure "$fixtures/m8/trace/main.xb" '実行時エラー: FileError: M8 sample'
cat > "$workdir/expected" <<OUTPUT
実行時エラー: FileError: M8 sample
  発生位置: $fixtures/m8/trace/library.xb:3:11
  呼び出し位置: $fixtures/m8/trace/main.xb:4:5
OUTPUT
cmp "$workdir/expected" "$workdir/stderr"

check_compile_failure "$fixtures/m8/invalid-optional.xb" "$fixtures/m8/invalid-optional.xb:6:15:" 'int'
check_compile_failure "$fixtures/m8/invalid-generic.xb" "$fixtures/m8/invalid-generic.xb:6:21:" '型引数の推論'
check_compile_failure "$fixtures/m8/invalid-finally.xb" "$fixtures/m8/invalid-finally.xb:7:13:" 'finally'

printf 'M8 optional, generic and exception smoke tests passed\n'
