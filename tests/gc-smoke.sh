# Sourced by smoke.sh with the allocation-checking runtime. Only this test
# feature reads collector knobs; distribution builds always use their defaults.
gc_case() {
    name=$1 budget=$2 interval=$3 expected_status=$4
    build "$fixtures/gc/$name.xbn"
    status=0
    XBN_GC_WORK_BUDGET=$budget XBN_GC_INTERVAL=$interval "$workdir/program" >"$workdir/stdout" 2>"$workdir/stderr" || status=$?
    test ! -s "$workdir/stderr" || { cat "$workdir/stderr" >&2; return 1; }
    test "$status" -eq "$expected_status"
    cmp - "$workdir/stdout"
}

gc_case manual 1 0 0 <<'OUTPUT'
true
0 true
2 false 0
OUTPUT

gc_case auto 2 64 0 <<'OUTPUT'
20000 false
true
20000 false
OUTPUT

gc_case stream-classification 1 0 0 <<'OUTPUT'
false
hello
record
true
0
3 false
OUTPUT

gc_case roots 5 0 0 <<'OUTPUT'
41
99
41
42
kept
41 73
73
17
91 0
false
OUTPUT

gc_case private-fields 1 0 0 <<'OUTPUT'
18 Node {value: 18}
true false
OUTPUT

gc_case exit 256 0 23 <<'OUTPUT'
cleanup
OUTPUT

gc_case leaves 1 0 0 <<'OUTPUT'
1 a 2 b
false 0
OUTPUT

build "$fixtures/gc/diagnostic.xbn"
status=0
XBN_GC_WORK_BUDGET=2 XBN_GC_INTERVAL=0 "$workdir/program" >"$workdir/stdout" 2>"$workdir/stderr" || status=$?
test "$status" -eq 1
test ! -s "$workdir/stdout"
grep -Fq 'preserved across collection' "$workdir/stderr"
grep -Fq 'diagnostic.xbn:6:' "$workdir/stderr"
test "$(grep -c '生存オブジェクト' "$workdir/stderr" || true)" = 0

# Both versions of the same scalar loop must raise the same checked exception,
# including its source and call locations. Isolate pending state in two processes.
build "$fixtures/gc/scalar-overflow.xbn"
for mode in idle busy; do
    status=0
    XBN_GC_WORK_BUDGET=2 XBN_GC_INTERVAL=0 "$workdir/program" "$mode" >"$workdir/stdout" 2>"$workdir/$mode.err" || status=$?
    test "$status" -eq 1
    if test "$mode" = idle; then state=false; else state=true; fi
    printf '%s\n' "$state" | cmp - "$workdir/stdout"
done
cmp "$workdir/idle.err" "$workdir/busy.err"
grep -Fq '例外型: OverflowError' "$workdir/idle.err"
grep -Fq 'scalar-overflow.xbn:8:' "$workdir/idle.err"

printf 'Bounded GC smoke tests passed\n'

gc_case constructor 1 0 23 <<'OUTPUT'
default true false
31 42
body true false
31 42
53
31 53
true false
31 42
53
exit true false
OUTPUT

gc_case method-defaults 1 0 0 <<'OUTPUT'
receiver
mark 5
replace 5
mark 7
body 31 6 7
5 53
53
receiver
mark 7
caught 53
receiver
argument failed
false
OUTPUT

gc_case generic-methods 1 0 0 <<'OUTPUT'
31 53
31
true false
OUTPUT


gc_case shared-struct 1 0 23 <<'OUTPUT'
31 42
7 31
true false
53 true
true false
61 true
true false
exit true false
OUTPUT
