# Sourced by smoke.sh.
run_xbn="$workdir/target/release/xbn"
run_dir="$workdir/run"
run_temp="$run_dir/temp"
mkdir -p "$run_dir/source" "$run_temp"

cat > "$run_dir/source/run program.xbn" <<'XBN'
import env
import files
import .support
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
pub func label() -> str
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
        "$run_xbn" run 'source/run program.xbn' -- 'two words' --flag \
        < input > "$workdir/stdout" 2> "$workdir/stderr"
) || status=$?
test "$status" -eq 19
printf '2 two words --flag\nstdin environment\nimported working directory\n' | cmp - "$workdir/stdout"
test ! -s "$workdir/stderr"
test -z "$(ls -A "$run_temp")"

test "$("$run_xbn" run examples/hello.xbn)" = 30

status=0
TMPDIR="$run_temp" "$run_xbn" run "$fixtures/m4/overflow.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
printf '7\n' | cmp - "$workdir/stdout"
check_runtime_diagnostic '実行時エラー: int の加算がオーバーフローしました'
test -z "$(ls -A "$run_temp")"

status=0
TMPDIR="$run_temp" "$run_xbn" run "$fixtures/m5/invalid-condition.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
test ! -s "$workdir/stdout"
grep -Fq "$fixtures/m5/invalid-condition.xbn:3:8:" "$workdir/stderr"
test -z "$(ls -A "$run_temp")"

# Register a host cleanup callback so this also detects an accidental return
# to C exit (and TLS destructors), not just an XBN finally being executed.
cat > "$run_dir/exit-hook.c" <<'C'
#include <stdio.h>
#include <stdlib.h>
static void on_exit_marker(void) { fputs("host cleanup\n", stderr); }
__attribute__((constructor)) static void register_hook(void) {
    if (atexit(on_exit_marker) != 0) abort();
}
C
exit_source="$fixtures/m8/exit-now.xbn"
"$run_xbn" build --emit=obj "$exit_source" -o "$run_dir/exit.o"
cc "$run_dir/exit.o" "$run_dir/exit-hook.c" "$workdir/target/release/libxb_runtime.a" \
    $native_libs -o "$run_dir/exit"
for mode in normal immediate; do
    status=0
    "$run_dir/exit" "$mode" 12 "$exit_source" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 12
    if [ "$mode" = normal ]; then
        printf 'host cleanup\n' | cmp - "$workdir/stderr"
    else
        test ! -s "$workdir/stderr"
        printf 'code\nnow\n' | cmp - "$workdir/stdout"
    fi
done

printf 'XBN run smoke tests passed\n'
