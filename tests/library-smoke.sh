# The caller supplies an actual distribution compiler and a fresh work directory.
libcase="$workdir/external-library"
mkdir -p "$libcase/source" "$libcase/app/lib" "$libcase/app/src"
# The nearest xbn.toml and files actually read are inputs. A registered but
# unused output is not: publishers must be able to rebuild in the same project.
guard="$libcase/guard"
mkdir -p "$guard/src" "$guard/lib"
printf '%s\n' '[dependencies]' 'example="lib/example.xbn.lib"' > "$guard/xbn.toml"
printf '%s\n' 'pub func value() -> int' '    return 1' 'endfunc' > "$guard/src/example.xbn"
cp "$guard/xbn.toml" "$guard/expected-config"
ln "$guard/xbn.toml" "$guard/hard"
ln -s xbn.toml "$guard/soft"
for mode in exe obj lib; do
    for output in xbn.toml hard soft; do
        if (
            case "$mode" in exe) set -- ;; *) set -- "--emit=$mode" ;; esac
            standalone_execute build "$@" "$guard/src/example.xbn" -o "$guard/$output"
        ) 2>"$guard/err"; then exit 1; fi
        grep -F '入力と出力' "$guard/err" >/dev/null
        cmp "$guard/expected-config" "$guard/xbn.toml"
    done
done
standalone_execute build --emit=lib "$guard/src/example.xbn" -o "$guard/lib/example.xbn.lib"
standalone_execute build --emit=lib "$guard/src/example.xbn" -o "$guard/lib/example.xbn.lib"
cp "$guard/lib/example.xbn.lib" "$guard/expected-lib"
printf '%s\n' 'invalid XBN source' > "$guard/src/example.xbn"
if standalone_execute build --emit=lib "$guard/src/example.xbn" -o "$guard/lib/example.xbn.lib" 2>"$guard/err"; then exit 1; fi
cmp "$guard/expected-lib" "$guard/lib/example.xbn.lib"
# Packaging a private same-spelled contract must never grant a built-in capability.
contract="$libcase/contracts"
mkdir -p "$contract"
cp tests/fixtures/library263/masks.xbn "$contract/masks.xbn"
sed -n '/^pub struct/,$p' "$contract/masks.xbn" > "$contract/genuine.xbn"
printf '%s\n' '[dependencies]' 'masks="masks.xbn.lib"' 'genuine="genuine.xbn.lib"' > "$contract/xbn.toml"
for name in masks genuine; do standalone_execute build --emit=lib "$contract/$name.xbn"; done
for expression in 'print(is_closed(value))' 'with n = value'; do
    body=$expression
    if [ "$expression" = 'with n = value' ]; then body=$(printf '%s\n' "$expression" '    print(n)' 'endwith'); fi
    for module in .masks masks .genuine genuine; do
        printf '%s\n' "import $module" 'func main()' "let value = ${module#.}.Marker(true)" "$body" 'endfunc' > "$contract/caller.xbn"
        case "$module" in
            *masks) if standalone_execute check "$contract/caller.xbn" 2>"$contract/err"; then exit 1; fi
                grep -E 'Closeable|ContextManager' "$contract/err" >/dev/null ;;
            *genuine) standalone_execute check "$contract/caller.xbn" ;;
        esac
    done
done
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
# A separately compiled scalar loop must also advance its caller's pending GC.
gc_case="$libcase/gc"
mkdir -p "$gc_case"
cp "$fixtures/gc/support.xbn" "$gc_case/support.xbn"
sed 's/^import \.gc_count$/import gc_count/' "$fixtures/gc/auto.xbn" > "$gc_case/auto.xbn"
standalone_execute build --emit=lib "$fixtures/gc/gc_count.xbn" -o "$gc_case/gc_count.xbn.lib"
printf '%s\n' '[dependencies]' 'gc_count = "gc_count.xbn.lib"' > "$gc_case/xbn.toml"
standalone_execute run "$fixtures/gc/auto.xbn" > "$gc_case/source.out"
standalone_execute run "$gc_case/auto.xbn" > "$gc_case/binary.out"
printf '%s\n' '20000 false' 'true' '20000 false' > "$gc_case/expected"
cmp "$gc_case/expected" "$gc_case/source.out"
cmp "$gc_case/source.out" "$gc_case/binary.out"

# A compiled library's public declarations can be imported by name, even
# when its original source is gone. Repeated import must initialize once.
sed 's/^import meter$/import (meter[make, fail], meter[*],)/; s/meter\.make/make/g; s/meter\.fail/fail/g' \
    "$libcase/app/src/main.xbn" > "$libcase/app/src/selected.xbn"
standalone_execute check "$libcase/app/src/selected.xbn"
standalone_execute run "$libcase/app/src/selected.xbn" > "$libcase/selected.out"
cmp "$libcase/run.out" "$libcase/selected.out"
cat > "$libcase/source/date_value.xbn" <<'XBN'
import datetime[Date, date]
pub func today() -> Date
    return date(2026, 12, 31)
endfunc
XBN
standalone_execute build --emit=lib "$libcase/source/date_value.xbn" -o "$libcase/app/lib/date_value.xbn.lib"
printf '%s\n' 'date_value = "lib/date_value.xbn.lib"' >> "$libcase/app/xbn.toml"
cat > "$libcase/app/src/date_value_main.xbn" <<'XBN'
import date_value[today]
import datetime[Date]
func main()
    let value: Date = today()
    print(value.year, value.month, value.day)
endfunc
XBN
standalone_execute run "$libcase/app/src/date_value_main.xbn" > "$libcase/date_value.out"
printf '%s\n' '2026 12 31' | cmp - "$libcase/date_value.out"

# An explicit dot still resolves local source, even if the manifest registers
# a binary of the same name. The unqualified import above must not select this.
printf '%s\n' 'pub func local_value() -> int' '    return 99' 'endfunc' > "$libcase/app/src/meter.xbn"
printf '%s\n' 'import .meter' 'func main()' '    print(meter.local_value())' 'endfunc' > "$libcase/app/src/local.xbn"
standalone_execute run "$libcase/app/src/local.xbn" | grep -Fx 99 >/dev/null
standalone_execute build "$libcase/app/src/main.xbn" -o "$libcase/program"
mv "$libcase/app/lib/meter.xbn.lib" "$libcase/removed-package"
"$libcase/program" > "$libcase/build.out"
cmp "$libcase/build.out" "$libcase/expected"

# The same shared cycles must survive or be collected just as in source form.
# Exercise globals, a suspended stream, a returned reference, a property
# receiver and exceptional control flow across a compiled module boundary.
cp "$fixtures/gc/support.xbn" "$libcase/source/support.xbn"
standalone_execute build --emit=lib "$libcase/source/support.xbn" -o "$libcase/app/lib/support.xbn.lib"
printf '%s\n' 'support = "lib/support.xbn.lib"' >> "$libcase/app/xbn.toml"
rm "$libcase/source/support.xbn"
sed 's/^import \.support$/import support/' "$fixtures/gc/roots.xbn" > "$libcase/app/src/roots.xbn"
standalone_execute run "$fixtures/gc/roots.xbn" > "$libcase/source-roots.out"
standalone_execute run "$libcase/app/src/roots.xbn" > "$libcase/binary-roots.out"
cmp "$libcase/source-roots.out" "$libcase/binary-roots.out"
grep -Fx 'false' "$libcase/binary-roots.out" >/dev/null

# The first managed global is owned before the following initializer fails.
# The caller must preserve the error and release only initialized fields.
cp tests/fixtures/library263/partial.xbn "$libcase/source/"
standalone_execute build --emit=lib "$libcase/source/partial.xbn" -o "$libcase/app/lib/partial.xbn.lib"
printf '%s\n' 'partial = "lib/partial.xbn.lib"' >> "$libcase/app/xbn.toml"
printf '%s\n' 'import partial' 'func main()' '    print(partial.size())' 'endfunc' > "$libcase/app/src/partial-main.xbn"
standalone_execute build "$libcase/app/src/partial-main.xbn" -o "$libcase/partial-program"
if "$libcase/partial-program" >"$libcase/partial.out" 2>"$libcase/partial.err"; then exit 1; fi
test ! -s "$libcase/partial.out"
grep -F 'ValueError: partial library initialization' "$libcase/partial.err" >/dev/null
if grep -F '生存オブジェクト' "$libcase/partial.err"; then exit 1; fi
