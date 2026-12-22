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
false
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

printf 'Bounded GC smoke tests passed\n'
