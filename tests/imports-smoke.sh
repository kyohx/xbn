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

# Test-module intrinsics are public names even though they do not use the
# standard runtime signature table.
cat > "$imports_dir/src/test_selected.xbn" <<'XBN'
import test[*]
func fail()
    throw ValueError("expected")
endfunc
func test_selected()
    assert(true)
    assert_equal(1, 1)
    assert_throws[ValueError](fail)
endfunc
XBN
check_xbn_test "$imports_dir/src/test_selected.xbn"
sed 's/import test\[\*\]/import test[assert, assert_equal, assert_throws]/' \
    "$imports_dir/src/test_selected.xbn" > "$imports_dir/src/test_individual.xbn"
check_xbn_test "$imports_dir/src/test_individual.xbn"

# Grouped import, selection, public aliases, enum values, standard constants,
# function values, duplicate selection and ordinary qualification coexist.
build "$fixtures/imports/selected.xbn"
printf '%s\n' '1 1 1 true true' '9' > "$workdir/expected"
"$workdir/program" > "$workdir/stdout"
cmp "$workdir/expected" "$workdir/stdout"
cp "$fixtures/imports/palette.xbn" "$imports_dir/src"
cat > "$imports_dir/src/exported.xbn" <<'XBN'
import .sample[*]
let hidden = 1
pub func over(n: int) -> int
    return n + value()
endfunc
func over(n: bool) -> int
    return 99
endfunc
pub func over(n: str) -> str
    return n
endfunc
pub interface Read
    func read() -> int
endinterface
pub struct Cell implements Read
    value: int
    func read() -> int
        return self.value
    endfunc
endstruct
pub func generic[T: Read](x: T) -> int
    return x.read()
endfunc
XBN
cat > "$imports_dir/src/positive.xbn" <<'XBN'
import .exported[over, Cell, Read, generic]
import .sample[Box]
func read[T: Read](value: T) -> int
    return value.read()
endfunc
func main()
    let cell = Cell(5)
    print(over(1), over("ok"), read(cell), generic(cell), Box(8).value)
endfunc
XBN
build "$imports_dir/src/positive.xbn"
test "$("$workdir/program")" = "2 ok 5 5 8"
for spec in 'import .sample[value], .exported[value]' 'import .exported[hidden]' 'import .exported[value]' 'import math[missing]' 'import string[len]' 'import random[int]' 'import json[*]' 'import .sample[value], .other[value]' 'import .other[value], .sample[value]'; do
    cp "$fixtures/imports/other.xbn" "$imports_dir/src"
    printf '%s\n' "$spec" 'func main()' 'endfunc' > "$imports_dir/src/invalid.xbn"
    check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:1:" 'エラー:'
done
printf '%s\n' 'import .sample[value]' 'func main()' '    print(sample.value())' 'endfunc' > "$imports_dir/src/invalid.xbn"
check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:3:" 'sample'
printf '%s\n' 'import .sample[value]' 'let value = 0' 'func main()' 'endfunc' > "$imports_dir/src/invalid.xbn"
check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:1:" '衝突'
printf '%s\n' 'import .exported[over]' 'func main()' '    print(over(true))' 'endfunc' > "$imports_dir/src/invalid.xbn"
check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/invalid.xbn:3:" 'over'
printf '%s\n' 'import .invalid[*]' > "$imports_dir/src/cycle.xbn"
printf '%s\n' 'import .cycle[*]' 'func main()' 'endfunc' > "$imports_dir/src/invalid.xbn"
check_compile_failure "$imports_dir/src/invalid.xbn" "$imports_dir/src/cycle.xbn:1:" '循環する import'
# First module occurrence determines startup order, while repeated selection
# and grouping never execute a module's initializer twice.
for module in first second; do
    cat > "$imports_dir/src/$module.xbn" <<XBN
let start = init_order()
func init_order() -> int
    print("$module")
    return 1
endfunc
pub func ${module}_value() -> int
    return start
endfunc
XBN
done
cat > "$imports_dir/src/init_order.xbn" <<'XBN'
import (.second[second_value], .first[*], .second[*], .first)
func main()
    print(first_value(), second_value(), first.first_value())
endfunc
XBN
build "$imports_dir/src/init_order.xbn"
printf '%s\n' 'second' 'first' '1 1 1' > "$workdir/expected"
"$workdir/program" > "$workdir/stdout"
cmp "$workdir/expected" "$workdir/stdout"
printf 'Selective import smoke tests passed\n'
