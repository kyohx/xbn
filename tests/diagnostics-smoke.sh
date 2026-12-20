# Sourced by check-smoke.sh. Check common CLI rendering before the runtime build.
cat > "$check_dir/diagnostic-type.xbn" <<'XBN'
func main()
    let value: str = 1
endfunc
XBN
check_rejects "$check_dir/diagnostic-type.xbn" \
    '変数 `value` の初期値: 型が一致しません。必要な型は `str`、実際の型は `int` です'
grep -Fq "$check_dir/diagnostic-type.xbn:2:22: エラー:" "$workdir/stderr"
grep -Fxq '  2 |     let value: str = 1' "$workdir/stderr"
grep -Fxq '    |                      ^' "$workdir/stderr"
grep -Fq 'ヒント: 文字列リテラルは二重引用符で囲んでください' "$workdir/stderr"
cp "$workdir/stderr" "$check_dir/expected-diagnostic"

status=0
"$check_xbn" build --emit=obj "$check_dir/diagnostic-type.xbn" -o "$check_dir/rejected.o" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
test ! -s "$workdir/stdout"
test ! -e "$check_dir/rejected.o"
cmp "$check_dir/expected-diagnostic" "$workdir/stderr"
status=0
"$check_xbn" run "$check_dir/diagnostic-type.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
test ! -s "$workdir/stdout"
cmp "$check_dir/expected-diagnostic" "$workdir/stderr"

cat > "$check_dir/diagnostic-missing.xbn" <<'XBN'
func main()
    let value: int =
endfunc
XBN
check_rejects "$check_dir/diagnostic-missing.xbn" '`=` の後に代入する値がありません'
grep -Fq "$check_dir/diagnostic-missing.xbn:2:21: エラー:" "$workdir/stderr"
cp "$workdir/stderr" "$check_dir/expected-diagnostic"
cp "$check_dir/diagnostic-missing.xbn" "$check_dir/original-source"
status=0
"$check_xbn" fmt "$check_dir/diagnostic-missing.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
test "$status" -eq 1
test ! -s "$workdir/stdout"
cmp "$check_dir/expected-diagnostic" "$workdir/stderr"
cmp "$check_dir/original-source" "$check_dir/diagnostic-missing.xbn"

cat > "$check_dir/diagnostic-closing.xbn" <<'XBN'
func main()
    if true then
        print(1)
endfunc
XBN
check_rejects "$check_dir/diagnostic-closing.xbn" '`endif`が必要です。見つかったのは `endfunc` です'
grep -Fq "開始位置: $check_dir/diagnostic-closing.xbn:2:5" "$workdir/stderr"
grep -Fxq '  2 |     if true then' "$workdir/stderr"

printf 'func main()\n' > "$check_dir/diagnostic-eof.xbn"
check_rejects "$check_dir/diagnostic-eof.xbn" '`endfunc`が必要です。見つかったのは ファイルの終わり です'
grep -Fq "$check_dir/diagnostic-eof.xbn:2:1: エラー:" "$workdir/stderr"
grep -Fxq '  2 | ' "$workdir/stderr"
grep -Fxq '    | ^' "$workdir/stderr"

printf 'func main()\r\n\tprint("日本語") @\r\nendfunc\r\n' > "$check_dir/日本語.xbn"
check_rejects "$check_dir/日本語.xbn" '使用できない文字です'
grep -Fq "$check_dir/日本語.xbn:2:15: エラー:" "$workdir/stderr"
grep -Fxq '  2 |     print("日本語") @' "$workdir/stderr"
grep -Fxq '    |                     ^' "$workdir/stderr"

cat > "$check_dir/diagnostic-unknown.xbn" <<'XBN'
func main()
    print(total)
endfunc
XBN
check_rejects "$check_dir/diagnostic-unknown.xbn" '未定義の名前です: total'
grep -Fq '名前のつづりと大文字・小文字' "$workdir/stderr"

cat > "$check_dir/diagnostic-arity.xbn" <<'XBN'
func greet(name: str, count: int = 1)
endfunc
func main()
    greet()
endfunc
XBN
check_rejects "$check_dir/diagnostic-arity.xbn" '必要な個数は 1〜2 個、実際の個数は 0 個です'

cat > "$check_dir/diagnostic_module.xbn" <<'XBN'
pub func value() -> int
    return true
endfunc
XBN
cat > "$check_dir/diagnostic-import.xbn" <<'XBN'
import .diagnostic_module
func main()
    print(diagnostic_module.value())
endfunc
XBN
check_rejects "$check_dir/diagnostic-import.xbn" '戻り値: 型が一致しません。必要な型は `int`、実際の型は `bool` です'
grep -Fq "$check_dir/diagnostic_module.xbn:2:12: エラー:" "$workdir/stderr"
grep -Fxq '  2 |     return true' "$workdir/stderr"

cat > "$check_dir/diagnostic-escape.xbn" <<'XBN'
func main()
    print("\q")
endfunc
XBN
check_rejects "$check_dir/diagnostic-escape.xbn" '文字列リテラルのエスケープが不正です'
grep -Fxq 'ヒント: エスケープのつづりを確認してください。改行は `\n`、タブは `\t`、バックスラッシュは `\\` と書きます' "$workdir/stderr"

cat > "$check_dir/diagnostic-argument-name.xbn" <<'XBN'
func show_message(text: str, newline: bool)
endfunc
func main()
    let f: func(str, bool) = show_message
    f("保存しました", newline=false)
endfunc
XBN
check_rejects "$check_dir/diagnostic-argument-name.xbn" '関数値を呼び出すときは引数名を指定できません'
grep -Fq "$check_dir/diagnostic-argument-name.xbn:5:17: エラー:" "$workdir/stderr"
grep -Fq '例: `f("保存しました", false)`' "$workdir/stderr"

cat > "$check_dir/diagnostic-field-name.xbn" <<'XBN'
struct Size
    width: int = 10
    height: int = width * 2
endstruct
func main()
    let s = Size(height=40)
endfunc
XBN
check_rejects "$check_dir/diagnostic-field-name.xbn" '1 番目のフィールド名は `width` です（指定: `height`）'
grep -Fq "$check_dir/diagnostic-field-name.xbn:6:18: エラー:" "$workdir/stderr"
grep -Fq '`height` は 2 番目のフィールドです' "$workdir/stderr"

cat > "$check_dir/diagnostic-nested-name.xbn" <<'XBN'
func id(x: int) -> int
    return x
endfunc
func outer(i: int)
endfunc
func outer(b: bool)
endfunc
func main()
    let f: func(int) -> int = id
    outer(f(x=1))
endfunc
XBN
check_rejects "$check_dir/diagnostic-nested-name.xbn" '関数値を呼び出すときは引数名を指定できません'
grep -Fq "$check_dir/diagnostic-nested-name.xbn:10:13: エラー:" "$workdir/stderr"
grep -Fq '例: `f(1)`' "$workdir/stderr"

printf 'Friendly diagnostic smoke tests passed\n'
