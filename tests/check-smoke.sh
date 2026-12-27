# Sourced by smoke.sh before building the runtime.
check_xbn="$workdir/target/release/xbn"
check_dir="$workdir/check"
mkdir "$check_dir"
cp "$fixtures/m6/modules/left.xbn" "$fixtures/m6/modules/shared.xbn" "$check_dir"
cat > "$check_dir/main.xbn" <<'XBN'
import .left

func main()
    print(left.value())
endfunc
XBN

PATH="$check_dir" "$check_xbn" check "$check_dir/main.xbn" \
    > "$workdir/stdout" 2> "$workdir/stderr"
test ! -s "$workdir/stdout"
test ! -s "$workdir/stderr"
test ! -e "$check_dir/main.o"

check_rejects() {
    status=0
    "$check_xbn" check "$1" > "$workdir/stdout" 2> "$workdir/stderr" || status=$?
    test "$status" -eq 1
    test ! -s "$workdir/stdout"
    grep -Fq "$2" "$workdir/stderr"
}

check_rejects "$check_dir/left.xbn" 'エントリーファイルに `func main()` が必要です'
check_rejects "$fixtures/m5/invalid-condition.xbn" \
    "$fixtures/m5/invalid-condition.xbn:3:8: エラー: "'型が一致しません。必要な型は `bool`、実際の型は `int` です'

printf 'func main()\n    continue\nendfunc\n' > "$check_dir/continue.xbn"
check_rejects "$check_dir/continue.xbn" \
    "$check_dir/continue.xbn:2:5: エラー: "'`continue` はループ内でのみ使えます'
printf 'func main()\n    while true\n        try\n        finally\n            continue\n        endtry\n    endwhile\nendfunc\n' > "$check_dir/continue.xbn"
check_rejects "$check_dir/continue.xbn" \
    "$check_dir/continue.xbn:5:13: エラー: "'`finally` の外へ `continue` できません'

cp "$fixtures/m6/invalid-import/broken.xbn" "$check_dir/shared.xbn"
check_rejects "$check_dir/main.xbn" "$check_dir/shared.xbn:3:12:"

check_string_source_rejects() {
    printf 'func main()\n    %s\nendfunc\n' "$1" > "$check_dir/text.xbn"
    check_rejects "$check_dir/text.xbn" "$2"
}

check_string_source_rejects 'let value: string = "text"' 'string'
check_string_source_rejects 'let value: str = 1' '必要な型は `str`、実際の型は `int` です'
check_string_source_rejects 'print(string.len("text"))' '未定義の名前です: string'
check_string_source_rejects 'print(len("text"))' \
    '`len()` の引数には配列、`bytes`、`dict`、`set` のいずれかが必要です'
check_string_source_rejects 'print(bytelen("text"))' 'bytelen'
check_string_source_rejects 'print(charat("text", 0))' 'charat'
check_string_source_rejects 'print(substr("text", 0, 1))' 'substr'

check_with_source_rejects() {
    {
        printf 'import files\n\nfunc main()\n'
        printf '%s\n' "$1"
        printf 'endfunc\n'
    } > "$check_dir/resource.xbn"
    check_rejects "$check_dir/resource.xbn" "$2"
}

check_with_source_rejects 'with file = 42
endwith' '`with` には組み込みの `ContextManager[T]` を実装した値が必要です'
check_with_source_rejects 'with file = files.open("data.bin", "rb")
    file = files.open("other.bin", "rb")
endwith' '読み取り専用の名前には代入できません: file'
check_with_source_rejects 'with file = files.open("data.bin", "rb")
endwith
files.close(file)' '未定義の名前です: file'
check_with_source_rejects 'with file = files.open("data.bin", "rb"), other = files.open("other.bin", "rb")
endwith' '改行'

check_stream_source_rejects() {
    printf '%s\n\nfunc main()\nendfunc\n' "$1" > "$check_dir/stream.xbn"
    check_rejects "$check_dir/stream.xbn" "$2"
}

check_stream_source_rejects 'func produce[T](value: T)
    yield value
endfunc' '`yield` を含む関数には `-> stream[T]` が必要です'
check_stream_source_rejects 'func produce() -> stream[int]
    yield "text"
endfunc' '必要な型は `int`、実際の型は `str` です'
check_stream_source_rejects 'func produce() -> stream[int]
    yield 1
    return 2
endfunc' '値を付けて `return` できません'
check_stream_source_rejects 'func produce() -> stream[int]
    try
        yield 1
    finally
        yield 2
    endtry
endfunc' '`finally` の中で `yield` は使えません'

. ./tests/diagnostics-smoke.sh
printf 'XBN check smoke tests passed\n'

# Check the constructor signature and definite initialization before emitting code.
cat > "$check_dir/constructor.xbn" <<'XBN'
struct Box
    private n: int
    init(value: int = 10)
        self.n = value
    endinit
endstruct
func main()
    let box = Box(value=2)
endfunc
XBN
"$check_xbn" check "$check_dir/constructor.xbn"
"$check_xbn" build --emit=obj "$check_dir/constructor.xbn" -o "$check_dir/constructor.o"
test -s "$check_dir/constructor.o"
sed -e 's/^    init(/    constructor(/' -e 's/^    endinit$/    endconstructor/' \
    "$check_dir/constructor.xbn" > "$check_dir/old-constructor.xbn"
check_rejects "$check_dir/old-constructor.xbn" 'init(...) … endinit'
if "$check_xbn" build --emit=obj "$check_dir/old-constructor.xbn" -o "$check_dir/old.o" 2>"$workdir/stderr"; then
    return 1
fi
test ! -e "$check_dir/old.o"
sed 's/self.n = value/self.n += value/' "$check_dir/constructor.xbn" > "$check_dir/incomplete.xbn"
check_rejects "$check_dir/incomplete.xbn" '未初期化のフィールド `n`'

# No object may be emitted for a concrete constructor with a missing assignment.
cat > "$check_dir/generic-incomplete.xbn" <<'XBN'
struct Box[T]
    private n: T?
    init(v: T, take: bool)
        if take then
            self.n = v
        endif
    endinit
endstruct
func main()
    let a = Box[int](1, false)
    let b = Box[str]("two", true)
endfunc
XBN
check_rejects "$check_dir/generic-incomplete.xbn" '未初期化のフィールド `n`'
if "$check_xbn" build --emit=obj "$check_dir/generic-incomplete.xbn" -o "$check_dir/incomplete.o" 2>"$workdir/stderr"; then
    return 1
fi
grep -Fq '未初期化のフィールド `n`' "$workdir/stderr"
test ! -e "$check_dir/incomplete.o"

# A public alias stays concrete when called across a module boundary.
cp "$fixtures/methods/generic_model.xbn" "$check_dir"
printf 'import .generic_model\nfunc main()\n    let v=generic_model.IntSlot[str]("s")\nendfunc\n' > "$check_dir/fixed-alias.xbn"
check_rejects "$check_dir/fixed-alias.xbn" '具体型を指す `IntSlot` に型引数は指定できません'

# Identical names and methods in different modules do not identify the same contract.
cp "$fixtures/m8/interfaces/contracts.xbn" "$check_dir/contracts.xbn"
cat > "$check_dir/other.xbn" <<'XBN'
pub interface Adds
    func add(n: int, factor: int) -> int
endinterface
XBN
cat > "$check_dir/wrong-contract.xbn" <<'XBN'
import .contracts
import .other

struct Meter implements other.Adds
    total: int

    func add(n: int, factor: int) -> int
        return self.total + n * factor
    endfunc
endstruct

func main()
    print(contracts.apply[Meter]([Meter(0)]))
endfunc
XBN
check_rejects "$check_dir/wrong-contract.xbn" 'Adds'
grep -Fq 'contracts.apply[Meter]' "$workdir/stderr"

# An implements clause cannot make an incompletely initialized self escape.
cat > "$check_dir/partial-receiver.xbn" <<'XBN'
interface Reads
    func read() -> int
endinterface

struct Meter implements Reads
    value: int

    init(n: int)
        inspect(self)
        self.value = n
    endinit

    func read() -> int
        return self.value
    endfunc
endstruct

func inspect[T: Reads](item: T)
    print(item.read())
endfunc

func main()
    print(Meter(9).read())
endfunc
XBN
check_rejects "$check_dir/partial-receiver.xbn" 'self'
grep -Fq 'inspect(self)' "$workdir/stderr"

# Generic contracts are nominal and apply to all type arguments.
cp "$fixtures/m8/interfaces/generic_contracts.xbn" "$check_dir"
cat > "$check_dir/wrong-generic-contract.xbn" <<'XBN'
import .generic_contracts

struct Meter implements generic_contracts.Reads[int]
    func read() -> int
        return 7
    endfunc
endstruct

func read_value[T, S: generic_contracts.Reads[T]](item: S) -> T
    return item.read()
endfunc

func main()
    print(read_value[str, Meter](Meter()))
endfunc
XBN
check_rejects "$check_dir/wrong-generic-contract.xbn" 'Reads'

cat > "$check_dir/partial-generic-receiver.xbn" <<'XBN'
interface Reads[T]
    func read() -> T
endinterface

struct Meter implements Reads[int]
    value: int

    init(n: int)
        inspect(self)
        self.value = n
    endinit

    func read() -> int
        return self.value
    endfunc
endstruct

func inspect[T, S: Reads[T]](item: S)
    let result = item.read()
endfunc

func main()
    print(Meter(9).read())
endfunc
XBN
check_rejects "$check_dir/partial-generic-receiver.xbn" 'self'
grep -Fq 'inspect(self)' "$workdir/stderr"
if "$check_xbn" build --emit=obj "$check_dir/partial-generic-receiver.xbn" -o "$check_dir/partial-generic.o" 2>"$workdir/stderr"; then
    return 1
fi
test ! -e "$check_dir/partial-generic.o"

# Only the built-in contract grants with; a matching name or method shape is not enough.
cat > "$check_dir/lookalike.xbn" <<'XBN'
pub interface ContextManager[T]
    func enter() -> T
    func exit()
endinterface
XBN
for contract in 'lookalike.ContextManager[int]' 'Closeable'; do
    cat > "$check_dir/wrong-context.xbn" <<XBN
import .lookalike
struct Gate implements $contract
    func enter() -> int
        return 1
    endfunc
    func exit()
    endfunc
    func close()
    endfunc
    func is_closed() -> bool
        return false
    endfunc
endstruct
func main()
    with value = Gate()
        print(value)
    endwith
endfunc
XBN
    check_rejects "$check_dir/wrong-context.xbn" '組み込みの `ContextManager[T]`'
done

cat > "$check_dir/rebind-context.xbn" <<'XBN'
struct Gate implements ContextManager[int]
    func enter() -> int
        return 1
    endfunc
    func exit()
    endfunc
endstruct
func use_gate[R, M: ContextManager[R]](gate: M)
    with value = gate
        value = value
    endwith
endfunc
func main()
    use_gate(Gate())
endfunc
XBN
check_rejects "$check_dir/rebind-context.xbn" '読み取り専用の名前には代入できません: value'

cat > "$check_dir/partial-context.xbn" <<'XBN'
struct Gate implements ContextManager[int]
    code: int
    init(n: int)
        with value = self
            print(value)
        endwith
        self.code = n
    endinit
    func enter() -> int
        return self.code
    endfunc
    func exit()
    endfunc
endstruct
func main()
    let gate = Gate(7)
endfunc
XBN
check_rejects "$check_dir/partial-context.xbn" '初期化中'
if "$check_xbn" build --emit=obj "$check_dir/partial-context.xbn" -o "$check_dir/partial-context.o" 2>"$workdir/stderr"; then
    return 1
fi
test ! -e "$check_dir/partial-context.o"
