# Sourced by smoke.sh after the function/module helpers are defined.
check_xbn_test "$fixtures/imports/test_imports.xbn"
build "$fixtures/imports/local_string.xbn"
test "$("$workdir/program")" = 42

imports_dir="$workdir/imports"
mkdir -p "$imports_dir/src"
cp "$fixtures/imports/sample.xbn" "$fixtures/imports/counter.xbn" "$imports_dir/src"
cat > "$imports_dir/src/main.xbn" <<'XBN'
import .sample
func main()
    print(sample.value())
endfunc
XBN
printf '@ wrong working directory\n' > "$imports_dir/sample.xbn"
(
    cd "$imports_dir"
    "$xbn" run src/main.xbn > "$workdir/stdout" 2> "$workdir/stderr"
)
test ! -s "$workdir/stderr"
test "$(cat "$workdir/stdout")" = 1

cat > "$imports_dir/src/invalid.xbn" <<'XBN'
import sample
func main()
endfunc
XBN
check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:1:8:" '未定義の標準モジュールです: sample'

cat > "$imports_dir/src/invalid.xbn" <<'XBN'
import .math
func main()
endfunc
XBN
check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:1:9:" 'math.xbn'

for source in 'import' 'import .' 'import ..sample' 'import ...sample' 'import.sample' 'import. sample' 'import . sample'; do
    printf '%s\nfunc main()\nendfunc\n' "$source" > "$imports_dir/src/invalid.xbn"
    check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:1:" 'エラー:'
done

cp "$fixtures/imports/string.xbn" "$imports_dir/src"
for first in 'import string' 'import .string'; do
    for second in 'import string' 'import .string'; do
        printf '%s\n%s\nfunc main()\nendfunc\n' "$first" "$second" > "$imports_dir/src/invalid.xbn"
        case "$second" in
            'import string') column=8 ;;
            'import .string') column=9 ;;
        esac
        check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:2:$column:" \
            'import する名前が重複しています: string'
        grep -Fq "開始位置: $imports_dir/src/invalid.xbn:1:" "$workdir/stderr"
    done
done
printf 'Explicit local import smoke tests passed\n'
