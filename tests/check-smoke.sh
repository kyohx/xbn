# Sourced by smoke.sh before building the runtime.
check_xbn="$workdir/target/release/xbn"
check_dir="$workdir/check"
mkdir "$check_dir"
cp "$fixtures/m6/modules/left.xbn" "$fixtures/m6/modules/shared.xbn" "$check_dir"
cat > "$check_dir/main.xbn" <<'XBN'
import left

func main()
    print(left.value())
endfunc
XBN

PATH="$check_dir" "$check_xbn" check "$check_dir/main.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stdout"
test ! -s "$workdir/stderr"
test ! -e "$check_dir/main.o"

check_rejects() {
    status=0
    "$check_xbn" check "$1" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    test ! -s "$workdir/stdout"
    grep -Fq "$2" "$workdir/stderr"
}

check_rejects "$check_dir/left.xbn" 'エントリーファイルに `func main()` が必要です'
check_rejects "$fixtures/m5/invalid-condition.xbn" \
    "$fixtures/m5/invalid-condition.xbn:3:8: "'`bool` 型の式が必要です'

cp "$fixtures/m6/invalid-import/broken.xbn" "$check_dir/shared.xbn"
check_rejects "$check_dir/main.xbn" "$check_dir/shared.xbn:3:12:"

printf 'XBN check smoke tests passed\n'
