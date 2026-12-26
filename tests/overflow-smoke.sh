# Sourced by smoke.sh.
overflow_dir="$workdir/overflow"
mkdir -p "$overflow_dir"
cat > "$overflow_dir/main.xbn" <<'XBN'
import env

struct Box
    n: int
endstruct

func identity(n: int) -> int
    return n
endfunc

func main()
    let hi = 9223372036854775807
    let lo = -9223372036854775808
    let divisor = -1
    print(env.args()[0])
    try
        print(9223372036854775807 + 1, hi + 1, lo - 1, hi * 2, -lo)
        print(lo // -1, lo // divisor, 2 ** 63, 3 ** 4294967296)
    catch e: OverflowError
        print("checked")
    endtry
    print(lo % divisor, 7 // divisor, 2.0 ** 3)
    let a = [hi, lo, hi]
    let b = Box(hi)
    try
        a[0] += 1
        a[1] -= 1
        a[2] *= 2
        b.n += identity(1)
        hi += 1
        print(b.n, hi)
    catch e: OverflowError
        print("checked update")
    endtry
    print(a[0], a[1], a[2])
    try
        a[3] += identity(hi + 1)
    catch e: IndexError
        print("index first")
    endtry
    try
        print(lo // identity(0))
    catch e: ZeroDivisionError
        print("zero")
    endtry
    try
        print(2 ** -1)
    catch e: ValueError
        print("negative")
    endtry
    try
        let matrix = array(0, 9223372036854775807, 2)
    catch e: OverflowError
        print("size")
    endtry
    try
        print(int(9223372036854775808.0))
    catch e: OverflowError
        print("cast")
    endtry
    for i = 9223372036854775807 to 9223372036854775807
        print("last")
    next
    for i = lo to lo step -1
        print("first")
    next
endfunc
XBN
cat > "$overflow_dir/checked" <<'OUT'
--overflow-checks=off
checked
0 -7 8.0
checked update
9223372036854775807 -9223372036854775808 9223372036854775807
index first
zero
negative
size
cast
last
first
OUT
cat > "$overflow_dir/wrapped" <<'OUT'
--overflow-checks=off
-9223372036854775808 -9223372036854775808 9223372036854775807 -2 -9223372036854775808
-9223372036854775808 -9223372036854775808 -9223372036854775808 2491309678558969857
0 -7 8.0
-9223372036854775808 -9223372036854775808
-9223372036854775808 9223372036854775807 -2
index first
zero
negative
size
cast
last
first
OUT
"$xbn" run "$overflow_dir/main.xbn" --overflow-checks=off > "$overflow_dir/default"
cmp "$overflow_dir/checked" "$overflow_dir/default"
"$xbn" run --overflow-checks=on "$overflow_dir/main.xbn" -- --overflow-checks=off > "$overflow_dir/on"
cmp "$overflow_dir/default" "$overflow_dir/on"
"$xbn" build --emit=obj --overflow-checks=off "$overflow_dir/main.xbn" -o "$overflow_dir/program.o"
cc "$overflow_dir/program.o" "$workdir/target/release/libxb_runtime.a" $native_libs -o "$overflow_dir/program"
"$overflow_dir/program" --overflow-checks=off > "$overflow_dir/off"
cmp "$overflow_dir/wrapped" "$overflow_dir/off"

cat > "$overflow_dir/test_wrap.xbn" <<'XBN'
import test
func test_wrap()
    test.assert_equal(9223372036854775807 + 1, -9223372036854775808)
endfunc
XBN
"$xbn" test --overflow-checks=off --quiet "$overflow_dir/test_wrap.xbn" > "$overflow_dir/result"
grep -Fq '1 passed, 0 failed, 0 errors' "$overflow_dir/result"
if "$xbn" test --quiet --overflow-checks=on "$overflow_dir/test_wrap.xbn" > "$overflow_dir/result" 2> "$workdir/stderr"; then
    exit 1
fi
grep -Fq OverflowError "$workdir/stderr"

cat > "$overflow_dir/constructor.xbn" <<'XBN'
struct Box
    n: int
    init()
        let x = 9223372036854775807 + 1
    endinit
endstruct
func main()
    let b = Box()
endfunc
XBN
"$xbn" check --overflow-checks=on "$overflow_dir/constructor.xbn"
if "$xbn" check --overflow-checks=off "$overflow_dir/constructor.xbn" 2> "$workdir/stderr"; then
    exit 1
fi
grep -Fq '未初期化のフィールド' "$workdir/stderr"
sed 's/let x = .*/let x = 1/' "$overflow_dir/constructor.xbn" > "$overflow_dir/missing.xbn"
cat > "$overflow_dir/constant.xbn" <<'XBN'
const BAD = 9223372036854775807 + 1
func main()
endfunc
XBN
for mode in on off; do
    if "$xbn" check --overflow-checks="$mode" "$overflow_dir/missing.xbn" 2> "$workdir/stderr"; then
        exit 1
    fi
    grep -Fq '未初期化のフィールド' "$workdir/stderr"
    if "$xbn" check --overflow-checks="$mode" "$overflow_dir/constant.xbn" 2> "$workdir/stderr"; then
        exit 1
    fi
    grep -Fq '定数式が int の範囲を超えています' "$workdir/stderr"
done
if "$xbn" check --overflow-checks=invalid "$overflow_dir/main.xbn" 2> "$workdir/stderr"; then
    exit 1
fi
if "$xbn" check --overflow-checks=on --overflow-checks=off "$overflow_dir/main.xbn" 2> "$workdir/stderr"; then
    exit 1
fi
