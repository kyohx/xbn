# The caller supplies an actual distribution compiler and a fresh work directory.
libcase="$workdir/external-library"
mkdir -p "$libcase/source" "$libcase/app/lib" "$libcase/app/src"
cp tests/fixtures/library263/meter.xbn "$libcase/source/meter.xbn"
cp tests/fixtures/library263/app/*.xbn "$libcase/app/src/"
standalone_execute build --emit=lib "$libcase/source/meter.xbn" --lib-version 1.2.3 -o "$libcase/app/lib/meter.xbn.lib"
# A source path and the process cwd cannot substitute for the manifest entry.
printf '%s\n' '[dependencies]' 'meter = "lib/meter.xbn.lib"' > "$libcase/app/xbn.toml"
rm "$libcase/source/meter.xbn"
standalone_execute check "$libcase/app/src/main.xbn"
standalone_execute run "$libcase/app/src/main.xbn" > "$libcase/run.out"
printf '%s\n' 'init:meter' '11 9' '12' 'caught' > "$libcase/expected"
cmp "$libcase/run.out" "$libcase/expected"
standalone_execute test --quiet "$libcase/app/src/test_meter.xbn" > "$libcase/test.out"
grep -F '1 passed, 0 failed, 0 errors' "$libcase/test.out" >/dev/null
printf '%s\n' 'import meter' 'func main()' '    print(meter.internal_only())' 'endfunc' > "$libcase/app/src/private.xbn"
if standalone_execute check "$libcase/app/src/private.xbn" 2>"$libcase/private.err"; then exit 1; fi
grep -F 'internal_only' "$libcase/private.err" >/dev/null
# An explicit dot still resolves local source, even if the manifest registers
# a binary of the same name. The unqualified import above must not select this.
printf '%s\n' 'pub func local_value() -> int' '    return 99' 'endfunc' > "$libcase/app/src/meter.xbn"
printf '%s\n' 'import .meter' 'func main()' '    print(meter.local_value())' 'endfunc' > "$libcase/app/src/local.xbn"
standalone_execute run "$libcase/app/src/local.xbn" | grep -Fx 99 >/dev/null
standalone_execute build "$libcase/app/src/main.xbn" -o "$libcase/program"
mv "$libcase/app/lib/meter.xbn.lib" "$libcase/removed-package"
"$libcase/program" > "$libcase/build.out"
cmp "$libcase/build.out" "$libcase/expected"
