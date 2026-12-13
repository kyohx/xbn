# Sourced by smoke.sh with a runtime that checks remaining allocations.

check_collections_output() {
    build "$fixtures/m7/$1"
    "$workdir/program" > "$workdir/stdout" 2> "$workdir/stderr"
    test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; return 1; }
    cmp - "$workdir/stdout"
}

check_xbn_test "$fixtures/m7/test_arrays.xbn"
check_xbn_test "$fixtures/m7/test_array_index.xbn"
check_xbn_test "$fixtures/m7/test_bytes_index.xbn"
check_xbn_test "$fixtures/m7/test_copy.xbn"
check_xbn_test "$fixtures/m7/test_associative_index.xbn"

check_collections_output text-bytes.xbn <<'OUTPUT'
3 6 😀
😀B true true
0 true
charat: IndexError
substr: IndexError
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

check_collections_output concat-chain.xbn <<'OUTPUT'
left
middle
right
日😀日😀終 日😀 日😀 5
日😀xy 日😀
before
failed
caught 日😀
cleanup
OUTPUT

check_xbn_test "$fixtures/m7/records/test_records.xbn"

check_collections_output associative.xbn <<'OUTPUT'
5 true
second
first
9 false
6
2 3 1 true
2
2
OUTPUT

check_runtime_failure "$fixtures/m7/shrunk-index.xbn" '実行時エラー: IndexError: 添字が範囲外です'
index_order_fixture="$fixtures/m7/array-index-error-order.xbn"
check_runtime_failure "$index_order_fixture" '実行時エラー: IndexError: 添字が範囲外です'
grep -Fqx "  発生位置: $index_order_fixture:7:5" "$workdir/stderr"
check_runtime_failure "$fixtures/m7/bounds.xbn" '実行時エラー: IndexError: 添字が範囲外です'
check_runtime_failure "$fixtures/m7/array-overflow.xbn" '実行時エラー: OverflowError: 格納サイズが範囲外です'
check_runtime_failure "$fixtures/m7/byte-range.xbn" '実行時エラー: ValueError: 値が範囲外です'
check_runtime_failure "$fixtures/m7/startup-failure.xbn" '実行時エラー: IndexError: 添字が範囲外です'
check_runtime_failure "$fixtures/m7/bad-utf8.xbn" '実行時エラー: ValueError: 値が範囲外です'
check_runtime_failure "$fixtures/m7/missing-key.xbn" '実行時エラー: KeyError: 辞書にキーが存在しません'
check_compile_failure "$fixtures/m7/static-index.xbn" "$fixtures/m7/static-index.xbn:4:18:" '添字が範囲外'

printf 'M7 collection and ownership smoke tests passed\n'
