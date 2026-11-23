# Sourced by smoke.sh.
run_xbc="$workdir/target/release/xbc"
run_dir="$workdir/run"
run_temp="$run_dir/temp"
mkdir -p "$run_dir/source" "$run_temp"

cat > "$run_dir/source/run program.xbn" <<'XBN'
import env
import files
import support
import system

func main()
    let args = env.args()
    print(len(args), args[0], args[1])
    print(input(), env.get("XBN_RUN_SAMPLE"))
    print(support.label(), files.read_text("relative.txt"))
    system.exit(19)
endfunc
XBN

cat > "$run_dir/source/support.xbn" <<'XBN'
pub func label() -> string
    return "imported"
endfunc
XBN
printf 'working directory' > "$run_dir/relative.txt"
printf 'stdin\n' > "$run_dir/input"

status=0
(
    cd "$run_dir"
    TMPDIR="$run_temp" XBN_RUN_SAMPLE=environment \
        XBN_RUNTIME="$workdir/target/release/libxb_runtime.a" \
        "$run_xbc" run 'source/run program.xbn' -- 'two words' --flag \
        < input > "$workdir/stdout" 2> "$workdir/stderr"
) || status=$?
test "$status" -eq 19
printf '2 two words --flag\nstdin environment\nimported working directory\n' | cmp - "$workdir/stdout"
test ! -s "$workdir/stderr"
test -z "$(ls -A "$run_temp")"

test "$("$run_xbc" run examples/hello.xbn)" = 30

status=0
TMPDIR="$run_temp" "$run_xbc" run "$fixtures/m4/overflow.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
printf '7\n' | cmp - "$workdir/stdout"
check_runtime_diagnostic '実行時エラー: int の加算がオーバーフローしました'
test -z "$(ls -A "$run_temp")"

status=0
TMPDIR="$run_temp" "$run_xbc" run "$fixtures/m5/invalid-condition.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
test ! -s "$workdir/stdout"
grep -Fq "$fixtures/m5/invalid-condition.xbn:3:8:" "$workdir/stderr"
test -z "$(ls -A "$run_temp")"

printf 'XBN run smoke tests passed\n'
