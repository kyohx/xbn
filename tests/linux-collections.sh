# Sourced by linux-smoke.sh with a runtime that checks remaining allocations.

check_collections_output() {
    build "$fixtures/m7/$1"
    "$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
    test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; return 1; }
    cmp - "$workdir/stdout"
}

check_no_output "$fixtures/m7/arrays.xb"

check_collections_output text-bytes.xb <<'OUTPUT'
3 6 😀
😀B true true
true
0
42
128
7
4 3 2
A😀B
1 2
OK!
match
OUTPUT

check_no_output "$fixtures/m7/records/main.xb"

check_collections_output associative.xb <<'OUTPUT'
5 true
second
first
9 false
6
2 3 1 true
2
2
OUTPUT

check_runtime_failure "$fixtures/m7/shrunk-index.xb" '実行時エラー: IndexError: 添字が範囲外です'
check_runtime_failure "$fixtures/m7/bounds.xb" '実行時エラー: IndexError: 添字が範囲外です'
check_runtime_failure "$fixtures/m7/array-overflow.xb" '実行時エラー: OverflowError: 格納サイズが範囲外です'
check_runtime_failure "$fixtures/m7/byte-range.xb" '実行時エラー: ValueError: 値が範囲外です'
check_runtime_failure "$fixtures/m7/startup-failure.xb" '実行時エラー: IndexError: 添字が範囲外です'
check_runtime_failure "$fixtures/m7/bad-utf8.xb" '実行時エラー: ValueError: 値が範囲外です'
check_runtime_failure "$fixtures/m7/missing-key.xb" '実行時エラー: KeyError: 辞書にキーが存在しません'
check_compile_failure "$fixtures/m7/static-index.xb" "$fixtures/m7/static-index.xb:4:18:" '添字が範囲外'

printf 'M7 collection and ownership smoke tests passed\n'
