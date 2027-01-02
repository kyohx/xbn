# XBN 組み込み関数・標準ライブラリリファレンス v0.2（ベータ）

XBN の組み込み関数と標準モジュールの公開関数をまとめた。動作規則は [組み込み関数・標準ライブラリ仕様](XBN-STANDARD-LIBRARY.md) と [言語仕様書](XBN-LANGUAGE-SPEC.md) を参照。

- 書式の `T`、`K`、`V` は型の位置を示す。`T 配列` は任意の階数の配列、`|` は型の選択肢、`...` は可変個の引数、`void` は戻り値がないことを示す。
- 各サンプルは独立した `.xbn` ファイルとして実行できる。ファイル例は空の作業ディレクトリで1例ずつ実行する。OS や標準入力、起動引数、ローカルサーバーに依存する例には条件を付記した。
- `import 名前` は標準モジュールまたは登録済みの外部ライブラリを読み込む。ローカルモジュールは `import .名前` と書く。公開名だけを取り込む書式は [言語仕様のモジュール節](XBN-LANGUAGE-SPEC.md#54-モジュール) を参照。

各APIをワーカーから利用できるかは[標準APIのスレッド安全性](XBN-THREAD-SAFETY-REFERENCE.md)を参照。

ユーザー定義の型に求めるメソッドを指定するには、[言語仕様のインターフェース](XBN-LANGUAGE-SPEC.md#インターフェース)と[ジェネリックインターフェース](XBN-LANGUAGE-SPEC.md#ジェネリックインターフェース)を参照。

## 目次

- [組み込み](#組み込み)
- [ContextManager](#contextmanager)
- [標準例外リファレンス](XBN-EXCEPTION-REFERENCE.md)
- [string](#string)
- [math](#math)
- [datetime](#datetime)
- [random](#random)
- [files](#files)
- [path](#path)
- [env](#env)
- [json](#json)
- [base64](#base64)
- [url](#url)
- [regex](#regex)
- [system](#system)
- [http](#http)
- [net](#net)
- [gc](#gc)
- [test](#test)
- [thread](#thread)
- [標準APIのスレッド安全性](XBN-THREAD-SAFETY-REFERENCE.md)

## 組み込み

### `print`

**関数名**　`print`

**モジュール名**　組み込み

**関数の書式**

```text
print(value, ...) -> void
```

**引数**

- `value, ...` — 表示する値を0個以上指定する。int、byte、float、bool、str、null、および対応する Optional を渡せる。

**戻り値**　戻り値はない。

**機能説明**　値を左から順に表示する。値の間には半角スペース1つを入れ、最後に改行する。引数を省略すると改行だけを出力する。

**サンプルコード**

```basic
func main()
    print("合計", 42, true)
endfunc
```

**サンプルコードの実行結果**

```text
合計 42 true
```

### `input`

**関数名**　`input`

**モジュール名**　組み込み

**関数の書式**

```text
input() -> str
input(prompt: str) -> str
```

**引数**

- `prompt` — 省略可能。標準出力に改行なしで表示し、入力待ちの前にフラッシュするメッセージ。

**戻り値**　行末を除いた文字列。空行は空文字列。

**機能説明**　標準入力を1行読む。LF と CRLF を取り除く。改行のない最終行も返す。入力が尽きた場合は EOFError、不正な UTF-8 には ValueError を送出する。main とワーカーで利用できる。他スレッドが読み取り中なら ResourceLimitError を送出し、プロンプトを表示しない。

**サンプルコード**

```basic
func main()
    let name = input("名前> ")
    print("こんにちは、" + name)
endfunc
```

**サンプルコードの実行結果**

標準入力に `Aya` と改行を渡した場合の標準出力。

```text
名前> こんにちは、Aya
```

### `read_line`

**関数名**　`read_line`

**モジュール名**　組み込み

**関数の書式**

```text
read_line() -> str?
```

**引数**

- なし。

**戻り値**　行末を除いた文字列。空行は空文字列、読み切った後の EOF は null。

**機能説明**　標準入力を1行読む。改行のない最終行も返す。不正な UTF-8 には ValueError を送出する。main とワーカーで利用できる。他スレッドが読み取り中なら ResourceLimitError を送出する。

**サンプルコード**

```basic
func main()
    print(read_line())
    print(read_line())
endfunc
```

**サンプルコードの実行結果**

標準入力に改行を含まない `hello` の5バイトを渡す。

```text
hello
null
```

### `int`

**関数名**　`int`

**モジュール名**　組み込み

**関数の書式**

```text
int(value: int | byte | float | str) -> int
```

**引数**

- `value` — 整数、バイト値、有限の浮動小数点数、または符号付き十進整数の文字列。

**戻り値**　変換した64ビット符号付き整数。

**機能説明**　float の端数はゼロ方向へ切り捨てる。float が非有限なら ValueError、切り捨て後の範囲外は OverflowError。文字列は前後の ASCII 空白を除いて全体を読み、不正または範囲外なら ValueError を送出する。

**サンプルコード**

```basic
func main()
    print(int("  -42 "), int(-3.9))
endfunc
```

**サンプルコードの実行結果**

```text
-42 -3
```

### `float`

**関数名**　`float`

**モジュール名**　組み込み

**関数の書式**

```text
float(value: float | int | byte | str) -> float
```

**引数**

- `value` — 数値または十進数表記の文字列。文字列では小数点や指数を使える。

**戻り値**　binary64 の浮動小数点数。

**機能説明**　整数の変換では丸めることがある。文字列は前後の ASCII 空白を除いて全体を読む。書式が不正な場合や変換結果が有限でない場合は `ValueError` を送出する。

**サンプルコード**

```basic
func main()
    print(float("1.25e-3"), float(3))
endfunc
```

**サンプルコードの実行結果**

```text
0.00125 3.0
```

### `bool`

**関数名**　`bool`

**モジュール名**　組み込み

**関数の書式**

```text
bool(value: bool | int | byte | float | str | T 配列) -> bool
```

**引数**

- `value` — 真偽値、数値、文字列または任意の階数の配列。空配列には要素型を指定する。

**戻り値**　変換した真偽値。

**機能説明**　数値のゼロ、空文字列、要素数0の配列は false。それ以外の数値・文字列・配列は true。NaN は true。bool は値を保つ。

**サンプルコード**

```basic
func main()
    print(bool(0), bool(-0.0), bool("false"), bool([1]))
endfunc
```

**サンプルコードの実行結果**

```text
false false true true
```

### `str`

**関数名**　`str`

**モジュール名**　組み込み

**関数の書式**

```text
str(value) -> str
```

**引数**

- `value` — int、byte、float、bool、str、null、またはこれらの型に対応する Optional。

**戻り値**　値を表示用に変換した文字列。

**機能説明**　数値や真偽値を表示形式に変換する。null は文字列 `null` になる。文字列はそのまま返す。

**サンプルコード**

```basic
func main()
    print("値=" + str(42), str(true), str(null))
endfunc
```

**サンプルコードの実行結果**

```text
値=42 true null
```

### `byte`

**関数名**　`byte`

**モジュール名**　組み込み

**関数の書式**

```text
byte(value: int) -> byte
```

**引数**

- `value` — 0〜255の整数。

**戻り値**　変換した1バイトの値。

**機能説明**　整数を byte に変換する。範囲外の値には ValueError を送出する。

**サンプルコード**

```basic
func main()
    let value: byte = byte(65)
    print(value)
endfunc
```

**サンプルコードの実行結果**

```text
65
```

### `len`

**関数名**　`len`

**モジュール名**　組み込み

**関数の書式**

```text
len(value: bytes | T 配列 | dict[K, V] | set[T]) -> int
len(value: T 配列, dimension: int) -> int
```

**引数**

- `value` — 長さを調べる値。バイト列はバイト、辞書は項目、配列と集合は要素を数える。
- `dimension` — 配列だけに指定できる0始まりの次元番号。

**戻り値**　全体の要素数、または指定した次元の長さ。

**機能説明**　配列の次元を省略すると総要素数を返す。次元番号が範囲外なら `IndexError` を送出する。文字列の長さには [`string.len()`](#stringlen) を使う。

**サンプルコード**

```basic
func main()
    let matrix = array(0, 3, 4)
    print(len(b"AB"), len(matrix), len(matrix, 1))
endfunc
```

**サンプルコードの実行結果**

```text
2 12 4
```

### `is_closed`

**関数名**　`is_closed`

**モジュール名**　組み込み

**関数の書式**

```text
is_closed(value: stream[T]) -> bool
is_closed(value: T) -> bool  (T: Closeable)
```

**引数**

- `value` — 状態を調べるストリーム、または組み込みの `Closeable` を実装した値。

**戻り値**　ストリームでは反復の後始末が済むと `true`。ハンドルでは閉じていれば `true`。構造体では `value.is_closed()` の戻り値。

**機能説明**　現在の状態を返す。読み込み、反復、クローズは行わない。型ごとの条件は [標準ライブラリ仕様の第1.7節](XBN-STANDARD-LIBRARY.md#17-クローズ状態) を参照。

**サンプルコード**

```basic
func numbers() -> stream[int]
    yield 1
    yield 2
endfunc

func main()
    let source = numbers()
    print(is_closed(source))
    for number in source
        print(number)
        break
    next
    print(is_closed(source))
endfunc
```

**サンプルコードの実行結果**

```text
false
1
true
```

### ContextManager

**契約**　`ContextManager[T]` を実装した値を `with` の右辺に指定できる。

| メソッド | 動作 |
| --- | --- |
| `enter() -> T` | ブロック内で使う値を返す。 |
| `exit()` | ブロックを抜けるとき、元の管理対象に対して呼ぶ。戻り値はない。 |

`enter()` が失敗した場合は `exit()` を呼ばない。終了条件は[言語仕様の第6.3節](XBN-LANGUAGE-SPEC.md#63-with-によるクローズ)を参照。

ファイルやソケットでは同じハンドルを受け取り、終了時に閉じる。[ファイルを閉じて記録する例](../examples/logged-file.xbn)では、管理対象とブロックで使う値の型が異なる。

### `format`

**関数名**　`format`

**モジュール名**　組み込み

**関数の書式**

```text
format(pattern: str, value, ...) -> str
```

**引数**

- `pattern` — コンパイル時定数の書式文字列。挿入箇所は `{}` または `{:書式}`、波括弧の文字は `{{` と `}}` を使う。
- `value, ...` — 置換箇所と同じ個数の値を指定する。

**戻り値**　すべての箇所を置換した文字列。

**機能説明**　f文字列と同じ書式を使う。`.2f` は小数点以下2桁、`04d` は十進のゼロ埋め、`X` は大文字の十六進で表示する。値と書式の不一致はコンパイルエラー。構造体の表示には公開フィールドだけを使う。

**サンプルコード**

```basic
func main()
    print(format("円周率 {:.2f} / 番号 {:04d}", 3.14159, 7))
endfunc
```

**サンプルコードの実行結果**

```text
円周率 3.14 / 番号 0007
```

### `array`

**関数名**　`array`

**モジュール名**　組み込み

**関数の書式**

```text
array(initial: T, first: int, ...) -> T 配列
```

**引数**

- `initial` — 全要素に使う初期値。次元の式より先に一度だけ評価する。
- `first` — 第1次元の長さ。0も指定できる。
- `...` — 第2次元以降の長さ。必要な数だけ順に指定し、各次元に0も指定できる。

**戻り値**　初期値で埋めた配列。長さの指定数が配列の階数になる。

**機能説明**　矩形配列を作る。参照型の初期値は全要素で参照先を共有する。負の長さには ValueError、総要素数のオーバーフローには OverflowError を送出する。

**サンプルコード**

```basic
func main()
    let matrix = array(7, 2, 3)
    print(len(matrix), matrix[1, 2])
endfunc
```

**サンプルコードの実行結果**

```text
6 7
```

### `copy`

**関数名**　`copy`

**モジュール名**　組み込み

**関数の書式**

```text
copy(value: T 配列) -> T 配列
copy(value: dict[K, V]) -> dict[K, V]
copy(value: set[T]) -> set[T]
copy(value: bytes) -> bytes
```

**引数**

- `value` — コピー元の配列、辞書、集合、バイト列。一度だけ評価する。

**戻り値**　引数と同じ型の新しいコンテナ。

**機能説明**　浅いコピーを作る。配列の階数と各次元の長さ、辞書の挿入順を保つ。コピー後の要素の置換や追加・削除は、元のコンテナに影響しない。各要素には通常の代入規則を適用するため、入れ子の参照型は参照先を共有する。構造体の要素はフィールドをコピーし、参照型フィールドの参照先を共有する。

構造体、列挙型、`bytes` 以外の基本型、関数値、ファイル・ソケット・ストリームを直接渡すとコンパイルエラーになる。Optional のコンテナは、非 `null` に絞り込むか `??` で値を取り出してから渡す。参照先まで再帰的にコピーする機能ではない。

**サンプルコード**

```basic
enum Cell
    Empty
    Black
    White
endenum

func main()
    let board = array(Cell.Empty, 8, 8)
    let trial = copy(board)
    trial[2, 3] = Cell.Black
    print(board[2, 3] == Cell.Empty, trial[2, 3] == Cell.Black)
    print(len(trial, 0), len(trial, 1))
endfunc
```

**サンプルコードの実行結果**

```text
true true
8 8
```

### `append`

**関数名**　`append`

**モジュール名**　組み込み

**関数の書式**

```text
append(target: T[], value: T) -> void
append(target: bytes, value: byte | int) -> void
```

**引数**

- `target` — 追記先の一次元配列またはバイト列。
- `value` — 追加する要素。bytes には0〜255の値を指定する。

**戻り値**　戻り値はない。

**機能説明**　末尾に1要素追加し、元の配列またはバイト列を更新する。バイト列の整数値が静的に範囲外と分かる場合はコンパイルエラー、実行時に判明した場合は ValueError。

**サンプルコード**

```basic
func main()
    let numbers = [1, 2]
    append(numbers, 3)
    let data = b"A"
    append(data, 66)
    print(numbers[2], decode(data))
endfunc
```

**サンプルコードの実行結果**

```text
3 AB
```

### `remove_at`

**関数名**　`remove_at`

**モジュール名**　組み込み

**関数の書式**

```text
remove_at(target: T[], index: int) -> void
```

**引数**

- `target` — 削除対象の一次元配列。
- `index` — 削除する要素の0始まりの位置。

**戻り値**　戻り値はない。

**機能説明**　指定要素を元の配列から削除し、後続を1つずつ詰める。範囲外には IndexError を送出する。

**サンプルコード**

```basic
func main()
    let numbers = [10, 20, 30]
    remove_at(numbers, 1)
    print(len(numbers), numbers[1])
endfunc
```

**サンプルコードの実行結果**

```text
2 30
```

### `sort`

**関数名**　`sort`

**モジュール名**　組み込み

**関数の書式**

```text
sort(target: T[]) -> void
```

**引数**

- `target` — 要素型が `byte`、`int`、`float`、`str` の一次元配列。

**戻り値**　戻り値はない。

**機能説明**　元の配列を昇順に並べ替える。文字列は Unicode コードポイント順に比較する。NaN が1つでもあれば、配列を変更せずに `ValueError` を送出する。

**サンプルコード**

```basic
func main()
    let scores = [80, 95, 60]
    sort(scores)
    print(scores[0], scores[1], scores[2])
endfunc
```

**サンプルコードの実行結果**

```text
60 80 95
```

### `reverse`

**関数名**　`reverse`

**モジュール名**　組み込み

**関数の書式**

```text
reverse(target: T[]) -> void
```

**引数**

- `target` — 逆順にする一次元配列。

**戻り値**　戻り値はない。

**機能説明**　元の配列の並びを反転する。配列を共有する変数にも反映される。

**サンプルコード**

```basic
func main()
    let stops = ["駅", "公園", "学校"]
    reverse(stops)
    print(stops[0], stops[1], stops[2])
endfunc
```

**サンプルコードの実行結果**

```text
学校 公園 駅
```

### `encode`

**関数名**　`encode`

**モジュール名**　組み込み

**関数の書式**

```text
encode(text: str) -> bytes
```

**引数**

- `text` — UTF-8 に符号化する文字列。

**戻り値**　UTF-8 バイト列。

**機能説明**　文字列をバイナリ入出力に渡せるバイト列へ変換する。

**サンプルコード**

```basic
func main()
    let data = encode("あ")
    print(len(data), decode(data))
endfunc
```

**サンプルコードの実行結果**

```text
3 あ
```

### `decode`

**関数名**　`decode`

**モジュール名**　組み込み

**関数の書式**

```text
decode(data: bytes) -> str
```

**引数**

- `data` — UTF-8 として読み取るバイト列。

**戻り値**　復号した文字列。

**機能説明**　バイト列を UTF-8 として復号する。不正な UTF-8 には ValueError を送出する。

**サンプルコード**

```basic
func main()
    print(decode(b"ABC"))
endfunc
```

**サンプルコードの実行結果**

```text
ABC
```

### `slice`

**関数名**　`slice`

**モジュール名**　組み込み

**関数の書式**

```text
slice(data: bytes, start: int, count: int) -> bytes
```

**引数**

- `data` — 切り出し元のバイト列。
- `start` — 0始まりのバイト位置。
- `count` — 切り出すバイト数。0も指定できる。

**戻り値**　指定範囲の新しいバイト列。

**機能説明**　範囲が元の長さに収まる必要がある。範囲外には IndexError を送出する。

**サンプルコード**

```basic
func main()
    print(decode(slice(b"ABCDE", 1, 3)))
endfunc
```

**サンプルコードの実行結果**

```text
BCD
```

### `get`

**関数名**　`get`

**モジュール名**　組み込み

**関数の書式**

```text
get(target: dict[K, V], key: K) -> V?
get(target: dict[K, V?], key: K) -> V?
```

**引数**

- `target` — 検索する辞書。
- `key` — 検索キー。

**戻り値**　見つかった値、または欠損時の null。値の型が Optional なら同じ Optional 型。

**機能説明**　キーがなくても例外を送出しない。欠損キーと格納済みの null は contains() で区別できる。

**サンプルコード**

```basic
func main()
    let scores = {"Aya": 90}
    print(get(scores, "Aya"), get(scores, "Ken"))
endfunc
```

**サンプルコードの実行結果**

```text
90 null
```

### `contains`

**関数名**　`contains`

**モジュール名**　組み込み

**関数の書式**

```text
contains(target: T[], value: T) -> bool
contains(target: dict[K, V], key: K) -> bool
contains(target: set[T], value: T) -> bool
```

**引数**

- `target` — 一次元配列、辞書、集合のいずれか。
- `key` — 辞書で探すキー。
- `value` — 配列または集合で探す要素。

**戻り値**　存在する場合は true、なければ false。

**機能説明**　配列では先頭から等しい要素を探す。数値は共通の数値型で比較する。NaN 同士は等しくない。比較できない要素型の配列には使えない。辞書ではキーだけを調べる。値に null が入っているキーも存在すると判定する。

**サンプルコード**

```basic
func main()
    let scores = {"Aya": 90}
    let codes: set[int] = {1, 2}
    print(contains(scores, "Aya"), contains(codes, 3))
endfunc
```

**サンプルコードの実行結果**

```text
true false
```

### `remove`

**関数名**　`remove`

**モジュール名**　組み込み

**関数の書式**

```text
remove(target: dict[K, V], key: K) -> void
```

**引数**

- `target` — 更新する辞書。
- `key` — 削除するキー。

**戻り値**　戻り値はない。

**機能説明**　キーと対応する値を辞書から取り除く。キーがない場合も正常終了する。

**サンプルコード**

```basic
func main()
    let scores = {"Aya": 90}
    remove(scores, "Aya")
    print(len(scores))
endfunc
```

**サンプルコードの実行結果**

```text
0
```

### `keys`

**関数名**　`keys`

**モジュール名**　組み込み

**関数の書式**

```text
keys(target: dict[K, V]) -> K[]
```

**引数**

- `target` — キーを取り出す辞書。

**戻り値**　キーを挿入順に並べた新しい配列。

**機能説明**　values() と同じ順番で取得するため、同じ添字のキーと値を対応づけられる。

**サンプルコード**

```basic
func main()
    let scores = {"Aya": 90, "Ken": 80}
    let names = keys(scores)
    print(names[0], names[1])
endfunc
```

**サンプルコードの実行結果**

```text
Aya Ken
```

### `values`

**関数名**　`values`

**モジュール名**　組み込み

**関数の書式**

```text
values(target: dict[K, V]) -> V[]
```

**引数**

- `target` — 値を取り出す辞書。

**戻り値**　値を挿入順に並べた新しい配列。

**機能説明**　keys() と同じ順番で値を取得する。

**サンプルコード**

```basic
func main()
    let scores = {"Aya": 90, "Ken": 80}
    let points = values(scores)
    print(points[0], points[1])
endfunc
```

**サンプルコードの実行結果**

```text
90 80
```

### `add`

**関数名**　`add`

**モジュール名**　組み込み

**関数の書式**

```text
add(target: set[T], value: T) -> void
```

**引数**

- `target` — 更新する集合。
- `value` — 追加する要素。

**戻り値**　戻り値はない。

**機能説明**　要素を集合に挿入する。既存の要素をもう一度追加しても要素数は変わらない。

**サンプルコード**

```basic
func main()
    let items: set[int] = {1}
    add(items, 2)
    add(items, 2)
    print(len(items))
endfunc
```

**サンプルコードの実行結果**

```text
2
```

### `union`

**関数名**　`union`

**モジュール名**　組み込み

**関数の書式**

```text
union(left: set[T], right: set[T]) -> set[T]
```

**引数**

- `left` — 左の集合。
- `right` — 要素型が left と同じ右の集合。

**戻り値**　演算結果を格納した新しい集合。

**機能説明**　両方の集合の和集合を作る。入力の集合はそのまま使える。

**サンプルコード**

```basic
func main()
    let a: set[int] = {1, 2}
    let b: set[int] = {2, 3}
    let result = union(a, b)
    print(len(result), contains(result, 2))
endfunc
```

**サンプルコードの実行結果**

```text
3 true
```

### `intersection`

**関数名**　`intersection`

**モジュール名**　組み込み

**関数の書式**

```text
intersection(left: set[T], right: set[T]) -> set[T]
```

**引数**

- `left` — 左の集合。
- `right` — 要素型が left と同じ右の集合。

**戻り値**　演算結果を格納した新しい集合。

**機能説明**　両方に含まれる要素の積集合を作る。入力の集合はそのまま使える。

**サンプルコード**

```basic
func main()
    let a: set[int] = {1, 2}
    let b: set[int] = {2, 3}
    let result = intersection(a, b)
    print(len(result), contains(result, 2))
endfunc
```

**サンプルコードの実行結果**

```text
1 true
```

## `string`

`import string` で、文字列の長さを調べたり、指定範囲を取り出したりできる。

### `string.len`

**関数名**　`string.len`

**モジュール名**　`string`

**関数の書式**

```text
string.len(text: str) -> int
```

**引数**

- `text` — 長さを調べる文字列。

**戻り値**　Unicode コードポイント数。

**機能説明**　Unicode コードポイントを1つずつ数える。空文字列なら `0` を返す。

**サンプルコード**

```basic
import string

func main()
    print(string.len("A😀"))
endfunc
```

**サンプルコードの実行結果**

```text
2
```

### `string.bytelen`

**関数名**　`string.bytelen`

**モジュール名**　`string`

**関数の書式**

```text
string.bytelen(text: str) -> int
```

**引数**

- `text` — UTF-8 でのバイト数を調べる文字列。

**戻り値**　UTF-8 のバイト数。

**機能説明**　複数バイトで表現される文字も符号化後のバイト数で数える。

**サンプルコード**

```basic
import string

func main()
    print(string.bytelen("A😀"))
endfunc
```

**サンプルコードの実行結果**

```text
5
```

### `string.charat`

**関数名**　`string.charat`

**モジュール名**　`string`

**関数の書式**

```text
string.charat(text: str, index: int) -> str
```

**引数**

- `text` — 取り出し元の文字列。
- `index` — 0始まりの Unicode コードポイント位置。

**戻り値**　1コードポイントを含む文字列。

**機能説明**　負の位置や文字列の末尾以降を指定すると `IndexError` を送出する。

**サンプルコード**

```basic
import string

func main()
    print(string.charat("A😀B", 1))
endfunc
```

**サンプルコードの実行結果**

```text
😀
```

### `string.substr`

**関数名**　`string.substr`

**モジュール名**　`string`

**関数の書式**

```text
string.substr(text: str, start: int, count: int) -> str
```

**引数**

- `text` — 切り出し元の文字列。
- `start` — 0始まりの開始位置。
- `count` — 切り出す Unicode コードポイント数。0も指定できる。

**戻り値**　指定範囲の部分文字列。

**機能説明**　開始位置と個数が文字列の範囲を外れると `IndexError` を送出する。末尾の位置から0個を切り出せる。

**サンプルコード**

```basic
import string

func main()
    print(string.substr("A😀B", 1, 2))
endfunc
```

**サンプルコードの実行結果**

```text
😀B
```

### `string.split`

**関数名**　`string.split`

**モジュール名**　`string`

**関数の書式**

```text
string.split(text: str, separator: str) -> str[]
```

**引数**

- `text` — 分割する文字列。
- `separator` — 区切りとする文字列。

**戻り値**　区切り文字列で分割した配列。

**機能説明**　先頭、末尾、連続する区切りが作る空要素も残す。空の区切り文字列は `ValueError` を送出する。

**サンプルコード**

```basic
import string

func main()
    let parts = string.split("赤,,青", ",")
    print(len(parts), parts[2])
endfunc
```

**サンプルコードの実行結果**

```text
3 青
```

### `string.join`

**関数名**　`string.join`

**モジュール名**　`string`

**関数の書式**

```text
string.join(parts: str[], separator: str) -> str
```

**引数**

- `parts` — 結合する文字列の配列。
- `separator` — 要素の間に挟む文字列。

**戻り値**　配列の要素を順に結んだ文字列。

**機能説明**　要素の間にだけ区切りを挟む。空の配列なら空文字列を返す。

**サンプルコード**

```basic
import string

func main()
    print(string.join(["千葉", "八千代"], " / "))
endfunc
```

**サンプルコードの実行結果**

```text
千葉 / 八千代
```

### `string.trim`

**関数名**　`string.trim`

**モジュール名**　`string`

**関数の書式**

```text
string.trim(text: str) -> str
```

**引数**

- `text` — 整形する文字列。

**戻り値**　両端の Unicode 空白を除いた文字列。

**機能説明**　半角・全角の空白やタブ、改行を両端から取り除く。文字列の途中にある空白は残す。

**サンプルコード**

```basic
import string

func main()
    print(string.trim("　青 りんご　"))
endfunc
```

**サンプルコードの実行結果**

```text
青 りんご
```

### `string.replace`

**関数名**　`string.replace`

**モジュール名**　`string`

**関数の書式**

```text
string.replace(text: str, old: str, new: str) -> str
```

**引数**

- `text` — 対象の文字列。
- `old` — 探す文字列。
- `new` — 置き換え後の文字列。

**戻り値**　一致した部分をすべて置き換えた文字列。

**機能説明**　先頭から順に探し、一致した範囲は再検索しない。`old` が空なら `ValueError` を送出する。

**サンプルコード**

```basic
import string

func main()
    print(string.replace("aaaaa", "aa", "X"))
endfunc
```

**サンプルコードの実行結果**

```text
XXa
```

### `string.find`

**関数名**　`string.find`

**モジュール名**　`string`

**関数の書式**

```text
string.find(text: str, part: str) -> int?
```

**引数**

- `text` — 検索対象の文字列。
- `part` — 探す文字列。

**戻り値**　最初に一致した位置。一致しなければ `null`。

**機能説明**　先頭を0として Unicode コードポイントで数える。空の文字列を探すと0を返す。

**サンプルコード**

```basic
import string

func main()
    print(string.find("東京😀駅", "駅") ?? -1)
endfunc
```

**サンプルコードの実行結果**

```text
3
```

### `string.starts_with`

**関数名**　`string.starts_with`

**モジュール名**　`string`

**関数の書式**

```text
string.starts_with(text: str, prefix: str) -> bool
```

**引数**

- `text` — 調べる文字列。
- `prefix` — 先頭で照合する文字列。

**戻り値**　先頭が一致すれば `true`。

**機能説明**　空の接頭辞はすべての文字列に一致する。

**サンプルコード**

```basic
import string

func main()
    print(string.starts_with("千葉県", "千葉"))
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `string.ends_with`

**関数名**　`string.ends_with`

**モジュール名**　`string`

**関数の書式**

```text
string.ends_with(text: str, suffix: str) -> bool
```

**引数**

- `text` — 調べる文字列。
- `suffix` — 末尾で照合する文字列。

**戻り値**　末尾が一致すれば `true`。

**機能説明**　空の接尾辞はすべての文字列に一致する。

**サンプルコード**

```basic
import string

func main()
    print(string.ends_with("記録.txt", ".txt"))
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `string.upper`

**関数名**　`string.upper`

**モジュール名**　`string`

**関数の書式**

```text
string.upper(text: str) -> str
```

**引数**

- `text` — 変換する文字列。

**戻り値**　Unicode の大文字に変換した文字列。

**機能説明**　言語や地域に依存しない大文字変換を使う。1コードポイントが複数になることもある。

**サンプルコード**

```basic
import string

func main()
    print(string.upper("Straße"))
endfunc
```

**サンプルコードの実行結果**

```text
STRASSE
```

### `string.lower`

**関数名**　`string.lower`

**モジュール名**　`string`

**関数の書式**

```text
string.lower(text: str) -> str
```

**引数**

- `text` — 変換する文字列。

**戻り値**　Unicode の小文字に変換した文字列。

**機能説明**　言語や地域に依存しない小文字変換を使う。1コードポイントが複数になることもある。

**サンプルコード**

```basic
import string

func main()
    print(string.lower("Hello 東京"))
endfunc
```

**サンプルコードの実行結果**

```text
hello 東京
```

## `math`

`math.PI` は円周率、`math.E` は自然対数の底を表す `float` 定数。

### `math.floor`

**関数名**　`floor`

**モジュール名**　`math`

**関数の書式**

```text
math.floor(x: float) -> float
```

**引数**

- `x` — 計算対象の数値。

**戻り値**　計算結果を表す浮動小数点数。

**機能説明**　負の無限大の方向へ丸める。NaN と符号付きの無限大はそのまま返す。

**サンプルコード**

```basic
import math

func main()
    print(math.floor(-2.3))
endfunc
```

**サンプルコードの実行結果**

```text
-3.0
```

### `math.ceil`

**関数名**　`ceil`

**モジュール名**　`math`

**関数の書式**

```text
math.ceil(x: float) -> float
```

**引数**

- `x` — 計算対象の数値。

**戻り値**　計算結果を表す浮動小数点数。

**機能説明**　正の無限大の方向へ丸める。NaN と符号付きの無限大はそのまま返す。

**サンプルコード**

```basic
import math

func main()
    print(math.ceil(-2.3))
endfunc
```

**サンプルコードの実行結果**

```text
-2.0
```

### `math.round`

**関数名**　`round`

**モジュール名**　`math`

**関数の書式**

```text
math.round(x: float) -> float
```

**引数**

- `x` — 計算対象の数値。

**戻り値**　計算結果を表す浮動小数点数。

**機能説明**　最も近い整数値へ丸める。ちょうど中間ならゼロから遠い方を選ぶ。NaN と符号付きの無限大はそのまま返す。

**サンプルコード**

```basic
import math

func main()
    print(math.round(2.5), math.round(-2.5))
endfunc
```

**サンプルコードの実行結果**

```text
3.0 -3.0
```

### `math.sqrt`

**関数名**　`sqrt`

**モジュール名**　`math`

**関数の書式**

```text
math.sqrt(x: float) -> float
```

**引数**

- `x` — 計算対象の数値。

**戻り値**　計算結果を表す浮動小数点数。

**機能説明**　平方根を求める。負の値のうち負のゼロを除いた値には NaN を返す。

**サンプルコード**

```basic
import math

func main()
    print(math.sqrt(9), math.sqrt(-1))
endfunc
```

**サンプルコードの実行結果**

```text
3.0 NaN
```

### `math.sin`

**関数名**　`sin`

**モジュール名**　`math`

**関数の書式**

```text
math.sin(x: float) -> float
```

**引数**

- `x` — ラジアン単位の角度。

**戻り値**　計算結果を表す浮動小数点数。

**機能説明**　正弦を求める。

**サンプルコード**

```basic
import math

func main()
    print(math.sin(0.0))
endfunc
```

**サンプルコードの実行結果**

```text
0.0
```

### `math.cos`

**関数名**　`cos`

**モジュール名**　`math`

**関数の書式**

```text
math.cos(x: float) -> float
```

**引数**

- `x` — ラジアン単位の角度。

**戻り値**　計算結果を表す浮動小数点数。

**機能説明**　余弦を求める。

**サンプルコード**

```basic
import math

func main()
    print(math.cos(0.0))
endfunc
```

**サンプルコードの実行結果**

```text
1.0
```

### `math.tan`

**関数名**　`tan`

**モジュール名**　`math`

**関数の書式**

```text
math.tan(x: float) -> float
```

**引数**

- `x` — ラジアン単位の角度。

**戻り値**　計算結果を表す浮動小数点数。

**機能説明**　正接を求める。

**サンプルコード**

```basic
import math

func main()
    print(math.tan(0.0))
endfunc
```

**サンプルコードの実行結果**

```text
0.0
```

### `math.log`

**関数名**　`log`

**モジュール名**　`math`

**関数の書式**

```text
math.log(x: float) -> float
```

**引数**

- `x` — 対数を求める数。

**戻り値**　自然対数。

**機能説明**　自然対数の底は e である。ゼロには負の無限大、負の数には `NaN` を返す。

**サンプルコード**

```basic
import math

func main()
    print(math.log(1))
endfunc
```

**サンプルコードの実行結果**

```text
0.0
```

### `math.log10`

**関数名**　`log10`

**モジュール名**　`math`

**関数の書式**

```text
math.log10(x: float) -> float
```

**引数**

- `x` — 対数を求める数。

**戻り値**　10 を底とする対数。

**機能説明**　ゼロには負の無限大、負の数には `NaN` を返す。

**サンプルコード**

```basic
import math

func main()
    print(math.log10(100.0))
endfunc
```

**サンプルコードの実行結果**

```text
2.0
```

### `math.exp`

**関数名**　`exp`

**モジュール名**　`math`

**関数の書式**

```text
math.exp(x: float) -> float
```

**引数**

- `x` — 指数。

**戻り値**　自然対数の底 e の `x` 乗。

**機能説明**　結果が浮動小数点の上限を超えると正の無限大になる。

**サンプルコード**

```basic
import math

func main()
    print(math.exp(0))
endfunc
```

**サンプルコードの実行結果**

```text
1.0
```

### `math.pow`

**関数名**　`pow`

**モジュール名**　`math`

**関数の書式**

```text
math.pow(x: float, y: float) -> float
```

**引数**

- `x` — 底。
- `y` — 指数。

**戻り値**　`x` の `y` 乗。

**機能説明**　指数が負の数や小数でも計算できる。有限な負の底と有限の非整数の指数には `NaN` を返す。ゼロ乗は `1.0` になる。

**サンプルコード**

```basic
import math

func main()
    print(math.pow(2, -3))
endfunc
```

**サンプルコードの実行結果**

```text
0.125
```

### `math.atan2`

**関数名**　`atan2`

**モジュール名**　`math`

**関数の書式**

```text
math.atan2(y: float, x: float) -> float
```

**引数**

- `y` — 縦方向の成分。
- `x` — 横方向の成分。

**戻り値**　正の x 軸から点 (x, y) までの角度（ラジアン）。

**機能説明**　両成分の符号から象限を区別し、−π から π までの角度を返す。引数は y、x の順に指定する。

**サンプルコード**

```basic
import math

func main()
    print(math.atan2(1, 0) > 0)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `math.min`

**関数名**　`min`

**モジュール名**　`math`

**関数の書式**

```text
math.min(a: int, b: int) -> int
math.min(a: float, b: float) -> float
```

**引数**

- `a` — 比較する値。
- `b` — もう一方の値。

**戻り値**　引数のうち小さい方。

**機能説明**　`int` 引数だけなら整数の精度を保つ。すべて `byte` の場合は、1つを `int` か `float` に明示変換する。`float` 引数があれば浮動小数点で比較する。`NaN` を含む場合は `NaN`、異符号のゼロでは `-0.0` を返す。

**サンプルコード**

```basic
import math

func main()
    print(math.min(3, -2))
endfunc
```

**サンプルコードの実行結果**

```text
-2
```

### `math.max`

**関数名**　`max`

**モジュール名**　`math`

**関数の書式**

```text
math.max(a: int, b: int) -> int
math.max(a: float, b: float) -> float
```

**引数**

- `a` — 比較する値。
- `b` — もう一方の値。

**戻り値**　引数のうち大きい方。

**機能説明**　`int` 引数だけなら整数の精度を保つ。すべて `byte` の場合は、1つを `int` か `float` に明示変換する。`float` 引数があれば浮動小数点で比較する。`NaN` を含む場合は `NaN`、異符号のゼロでは `+0.0` を返す。

**サンプルコード**

```basic
import math

func main()
    print(math.max(-1.5, 2.0))
endfunc
```

**サンプルコードの実行結果**

```text
2.0
```

### `math.clamp`

**関数名**　`clamp`

**モジュール名**　`math`

**関数の書式**

```text
math.clamp(x: int, min: int, max: int) -> int
math.clamp(x: float, min: float, max: float) -> float
```

**引数**

- `x` — 範囲に収める値。
- `min` — 下限。
- `max` — 上限。

**戻り値**　下限未満なら下限、上限を超えたら上限。それ以外は元の値。

**機能説明**　`int` 引数だけなら整数の精度を保つ。すべて `byte` の場合は、1つを `int` か `float` に明示変換する。`float` 引数があれば浮動小数点で比較する。下限が上限を超える場合は `ValueError` を送出する。それ以外で引数に `NaN` があれば `NaN` を返す。範囲内のゼロの符号は変えない。

**サンプルコード**

```basic
import math

func main()
    print(math.clamp(110, min=0, max=100))
endfunc
```

**サンプルコードの実行結果**

```text
100
```

### `math.abs`

**関数名**　`abs`

**モジュール名**　`math`

**関数の書式**

```text
math.abs(x: int) -> int
math.abs(x: float) -> float
```

**引数**

- `x` — 絶対値を求める数値。

**戻り値**　入力と同じ型の絶対値。

**機能説明**　int の最小値は絶対値を表せないため OverflowError を送出する。

**サンプルコード**

```basic
import math

func main()
    print(math.abs(-5), math.abs(-2.5))
endfunc
```

**サンプルコードの実行結果**

```text
5 2.5
```

## `datetime`

### `datetime.now`

**関数名**　`now`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.now() -> datetime.DateTime
```

**引数**

- なし。

**戻り値**　現在の時点。内部表現は UTC。

**機能説明**　システム時計から現在の時点を取得する。既定の表示には OS のローカル時刻を使う。

**サンプルコード**

```basic
import datetime
import string

func main()
    let stamp = datetime.now()
    print(string.len(datetime.format(stamp, "%Y-%m-%d")))
endfunc
```

**サンプルコードの実行結果**

日付文字列そのものは実行時点で変わる。

```text
10
```

### `datetime.date`

**関数名**　`date`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.date(year: int, month: int, day: int) -> datetime.Date
datetime.date(value: datetime.DateTime, zone: datetime.Zone = datetime.Zone.Local) -> datetime.Date
```

**引数**

- `year` — グレゴリオ暦の年。1〜9999。
- `month` — 月。1〜12。
- `day` — 日。指定した年と月に存在する日を指定する。
- `value` — 日付を取り出す時点。
- `zone` — 日時の基準。省略時は `datetime.Zone.Local`（OS のローカル時刻）。UTC には `datetime.Zone.Utc` を指定する。

**戻り値**　year、month、day を持つ日付の値。

**機能説明**　年月日から日付を作るか、指定した時点の現地日付を返す。存在しない日付や範囲外の年には `ValueError` を送出する。

**サンプルコード**

```basic
import datetime

func main()
    let day = datetime.date(2000, 2, 29)
    print(day.year, day.month, day.day)
    let stamp = datetime.datetime(2026, 1, 1, 2, 30, 0, datetime.Zone.Utc)
    let utc = datetime.date(stamp, datetime.Zone.Utc)
    print(utc.year, utc.month, utc.day)
endfunc
```

**サンプルコードの実行結果**

```text
2000 2 29
2026 1 1
```

### `datetime.time`

**関数名**　`time`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.time(hour: int, minute: int, second: int) -> datetime.Time
```

**引数**

- `hour` — 時。0〜23。
- `minute` — 分。0〜59。
- `second` — 秒。0〜59。

**戻り値**　hour、minute、second を持つ時刻の値。

**機能説明**　日付やタイムゾーンを持たない時刻を作る。範囲外は ValueError。

**サンプルコード**

```basic
import datetime

func main()
    let clock = datetime.time(23, 5, 9)
    print(clock.hour, clock.minute, clock.second)
endfunc
```

**サンプルコードの実行結果**

```text
23 5 9
```

### `datetime.datetime`

**関数名**　`datetime`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.datetime(year: int, month: int, day: int, hour: int, minute: int, second: int, zone: datetime.Zone = datetime.Zone.Local) -> datetime.DateTime
```

**引数**

- `year` — グレゴリオ暦の年。1〜9999。
- `month` — 月。1〜12。
- `day` — 日。指定した年と月に存在する日を指定する。
- `hour` — 時。0〜23。
- `minute` — 分。0〜59。
- `second` — 秒。0〜59。
- `zone` — 日時の基準。省略時は `datetime.Zone.Local`（OS のローカル時刻）。UTC には `datetime.Zone.Utc` を指定する。

**戻り値**　UTC で保持する時点。

**機能説明**　指定した基準で年月日と時分秒を解釈する。夏時間の切り替えなどで存在しないローカル時刻や、複数の時点に対応するローカル時刻には `ValueError` を送出する。

**サンプルコード**

```basic
import datetime

func main()
    let stamp = datetime.datetime(2026, 12, 1, 10, 30, 0)
    print(datetime.format(stamp, "%Y-%m-%d %H:%M:%S"))
endfunc
```

**サンプルコードの実行結果**

```text
2026-12-01 10:30:00
```

### `datetime.format`

**関数名**　`format`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.format(value: datetime.DateTime, pattern: str, zone: datetime.Zone = datetime.Zone.Local) -> str
```

**引数**

- `value` — 表示する時点。
- `pattern` — `%Y` は年、`%m` は月、`%d` は日、`%H` は時、`%M` は分、`%S` は秒、`%%` はパーセント記号。
- `zone` — 日時の基準。省略時は `datetime.Zone.Local`（OS のローカル時刻）。UTC には `datetime.Zone.Utc` を指定する。

**戻り値**　指定した書式の日時文字列。

**機能説明**　指定した基準で時点を表示する。書式は実行時にも指定できる。未対応の指定子や末尾の単独の % には ValueError。

**サンプルコード**

```basic
import datetime

func main()
    let zone = datetime.Zone.Utc
    let stamp = datetime.datetime(2026, 12, 1, 10, 30, 0, zone)
    print(datetime.format(stamp, "%H:%M %%", zone))
endfunc
```

**サンプルコードの実行結果**

```text
10:30 %
```

### `datetime.parse_rfc3339`

**関数名**　`parse_rfc3339`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.parse_rfc3339(text: str) -> datetime.DateTime
```

**引数**

- `text` — `Z` または数値オフセット付きの RFC 3339 日時文字列。

**戻り値**　入力が表す時点。元のオフセットは保持しない。

**機能説明**　小数秒は9桁まで受け付ける。不正な入力には `ValueError` を送出する。[対応範囲](XBN-STANDARD-LIBRARY.md#rfc-3339-の読み書き)を参照。

**サンプルコード**

```basic
import datetime

func main()
    let stamp = datetime.parse_rfc3339("2026-12-20T00:30:00+09:00")
    print(datetime.format(stamp, "%Y-%m-%d %H:%M", datetime.Zone.Utc))
endfunc
```

**サンプルコードの実行結果**

```text
2026-12-19 15:30
```

### `datetime.format_rfc3339`

**関数名**　`format_rfc3339`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.format_rfc3339(value: datetime.DateTime) -> str
```

**引数**

- `value` — 書き出す時点。

**戻り値**　UTC オフセット `+00:00` 付きの日時文字列。

**機能説明**　元の時点のナノ秒精度を保つ。小数部がゼロなら省略する。

**サンプルコード**

```basic
import datetime

func main()
    let stamp = datetime.parse_rfc3339("2026-12-20T09:00:00.125+09:00")
    print(datetime.format_rfc3339(stamp))
endfunc
```

**サンプルコードの実行結果**

```text
2026-12-20T00:00:00.125+00:00
```

### `datetime.days`

**関数名**　`days`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.days(count: int) -> datetime.Duration
```

**引数**

- `count` — 期間を 日 単位で指定する。負の値も使える。

**戻り値**　秒とナノ秒で表す期間。

**機能説明**　日 単位の値から期間を作る。1日は常に86,400秒。夏時間の切り替えをまたいでも同じ長さ。 格納範囲を超えると OverflowError。

**サンプルコード**

```basic
import datetime

func main()
    print(datetime.total_seconds(datetime.days(1)))
endfunc
```

**サンプルコードの実行結果**

```text
86400.0
```

### `datetime.hours`

**関数名**　`hours`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.hours(count: int) -> datetime.Duration
```

**引数**

- `count` — 期間を 時間 単位で指定する。負の値も使える。

**戻り値**　秒とナノ秒で表す期間。

**機能説明**　時間 単位の値から期間を作る。1時間を3,600秒として扱う。 格納範囲を超えると OverflowError。

**サンプルコード**

```basic
import datetime

func main()
    print(datetime.total_seconds(datetime.hours(3)))
endfunc
```

**サンプルコードの実行結果**

```text
10800.0
```

### `datetime.seconds`

**関数名**　`seconds`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.seconds(count: float) -> datetime.Duration
```

**引数**

- `count` — 期間を 秒 単位で指定する。負の値も使える。

**戻り値**　秒とナノ秒で表す期間。

**機能説明**　秒 単位の値から期間を作る。小数部をナノ秒精度に丸める。NaN と無限大には ValueError。 格納範囲を超えると OverflowError。

**サンプルコード**

```basic
import datetime

func main()
    print(datetime.total_seconds(datetime.seconds(1.25)))
endfunc
```

**サンプルコードの実行結果**

```text
1.25
```

### `datetime.total_seconds`

**関数名**　`total_seconds`

**モジュール名**　`datetime`

**関数の書式**

```text
datetime.total_seconds(value: datetime.Duration) -> float
```

**引数**

- `value` — 秒に換算する期間。

**戻り値**　端数を含む総秒数。

**機能説明**　期間の符号とナノ秒部分を含めて秒へ換算する。浮動小数点数への変換時に丸めることがある。

**サンプルコード**

```basic
import datetime

func main()
    let elapsed = datetime.hours(1) - datetime.seconds(0.25)
    print(datetime.total_seconds(elapsed))
endfunc
```

**サンプルコードの実行結果**

```text
3599.75
```

## `random`

### `random.seed`

**関数名**　`seed`

**モジュール名**　`random`

**関数の書式**

```text
random.seed(seed: int) -> void
```

**引数**

- `seed` — 乱数列の初期値。負の整数も使える。

**戻り値**　戻り値はない。

**機能説明**　乱数列を初期化し直す。同じ xbn バージョンでは同じシードと呼び出し順から同じ列を得られる。省略時の乱数列は自動初期化される。

**サンプルコード**

```basic
import random

func main()
    random.seed(42)
    let first = random.int(1, 6)
    random.seed(42)
    print(first == random.int(1, 6))
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `random.int`

**関数名**　`int`

**モジュール名**　`random`

**関数の書式**

```text
random.int(min: int, max: int) -> int
```

**引数**

- `min` — 範囲の下限。
- `max` — 範囲の上限。

**戻り値**　両端を含む範囲から選んだ整数。

**機能説明**　各整数を一様に選ぶ。min が max より大きい場合は ValueError を送出する。

**サンプルコード**

```basic
import random

func main()
    let die = random.int(1, 6)
    print(die >= 1 and die <= 6)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `random.float`

**関数名**　`float`

**モジュール名**　`random`

**関数の書式**

```text
random.float() -> float
```

**引数**

- なし。

**戻り値**　0.0 以上 1.0 未満の値。

**機能説明**　この範囲の擬似乱数を生成する。

**サンプルコード**

```basic
import random

func main()
    let n = random.float()
    print(n >= 0.0 and n < 1.0)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

## `files`

### `files.read_text`

**関数名**　`read_text`

**モジュール名**　`files`

**関数の書式**

```text
files.read_text(path: str) -> str
```

**引数**

- `path` — 読み取るファイルへのパス。

**戻り値**　ファイル全体を UTF-8 として復号した文字列。

**機能説明**　BOM と改行をそのまま保持する。不正な UTF-8 には ValueError、OS による読み取り失敗には FileError を送出する。

**サンプルコード**

```basic
import files

func main()
    files.write_text("example.txt", "こんにちは")
    print(files.read_text("example.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
こんにちは
```

### `files.write_text`

**関数名**　`write_text`

**モジュール名**　`files`

**関数の書式**

```text
files.write_text(path: str, text: str) -> void
```

**引数**

- `path` — 書き込み先のパス。
- `text` — UTF-8 として書き込む文字列。

**戻り値**　戻り値はない。

**機能説明**　ファイルを作成するか、既存の内容を置き換える。改行を変換せず BOM を自動追加しない。失敗時は FileError。

**サンプルコード**

```basic
import files

func main()
    files.write_text("example.txt", "Hello")
    print(files.read_text("example.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
Hello
```

### `files.read_bytes`

**関数名**　`read_bytes`

**モジュール名**　`files`

**関数の書式**

```text
files.read_bytes(path: str) -> bytes
```

**引数**

- `path` — 読み取るファイルへのパス。

**戻り値**　ファイル全体のバイト列。

**機能説明**　文字コードの解釈をせず全体を読み込む。失敗時は FileError。

**サンプルコード**

```basic
import files

func main()
    files.write_bytes("example.bin", b"ABC")
    print(len(files.read_bytes("example.bin")))
endfunc
```

**サンプルコードの実行結果**

```text
3
```

### `files.write_bytes`

**関数名**　`write_bytes`

**モジュール名**　`files`

**関数の書式**

```text
files.write_bytes(path: str, data: bytes) -> void
```

**引数**

- `path` — 書き込み先のパス。
- `data` — 書き込むバイト列。

**戻り値**　戻り値はない。

**機能説明**　指定バイト列でファイルを新規作成または上書きする。失敗時は FileError。

**サンプルコード**

```basic
import files

func main()
    files.write_bytes("example.bin", b"A\x00B")
    print(files.read_bytes("example.bin")[1])
endfunc
```

**サンプルコードの実行結果**

```text
0
```

### `files.open`

**関数名**　`open`

**モジュール名**　`files`

**関数の書式**

```text
files.open(path: str, mode: str) -> files.File
```

**引数**

- `path` — 開くファイルへのパス。
- `mode` — `rb` は既存ファイルを読み取り、`wb` は作成または切り詰めて書き込み、`ab` は作成または追記。

**戻り値**　ファイル位置と開閉状態を共有するファイルハンドル。

**機能説明**　バイナリモードで開く。不正なモードには ValueError、OS エラーには FileError。最後の参照がなくなると閉じる。

**サンプルコード**

```basic
import files

func main()
    files.write_bytes("example.bin", b"ABC")
    let handle: files.File = files.open("example.bin", "rb")
    print(decode(files.read(handle, 1)))
    files.close(handle)
endfunc
```

**サンプルコードの実行結果**

```text
A
```

### `files.close`

**関数名**　`close`

**モジュール名**　`files`

**関数の書式**

```text
files.close(handle: files.File) -> void
```

**引数**

- `handle` — 閉じるファイルハンドル。

**戻り値**　戻り値はない。

**機能説明**　同じハンドルを共有する全変数で閉じた状態になる。再度閉じても正常終了する。閉じたハンドルの読み書きには FileError。

**サンプルコード**

```basic
import files

func main()
    let handle = files.open("example.bin", "wb")
    files.close(handle)
    files.close(handle)
    try
        files.write(handle, b"A")
    catch err: FileError
        print("closed")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
closed
```

### `files.read`

**関数名**　`read`

**モジュール名**　`files`

**関数の書式**

```text
files.read(handle: files.File, count: int) -> bytes
```

**引数**

- `handle` — 読み取り用に開いたハンドル。
- `count` — 読み取る最大バイト数。0は位置を進めず、負の値には ValueError。

**戻り値**　読み取ったバイト列。EOF では空。

**機能説明**　現在位置から指定した最大数まで読み、読んだ分だけ位置を進める。モード不一致、閉鎖済み、I/O 失敗には FileError。

**サンプルコード**

```basic
import files

func main()
    files.write_bytes("example.bin", b"ABC")
    let handle = files.open("example.bin", "rb")
    print(decode(files.read(handle, 2)), decode(files.read(handle, 2)), len(files.read(handle, 2)))
    files.close(handle)
endfunc
```

**サンプルコードの実行結果**

```text
AB C 0
```

### `files.write`

**関数名**　`write`

**モジュール名**　`files`

**関数の書式**

```text
files.write(handle: files.File, data: bytes) -> void
```

**引数**

- `handle` — 書き込みまたは追記用に開いたハンドル。
- `data` — 書き込むバイト列。

**戻り値**　戻り値はない。

**機能説明**　全バイトを書き込む。閉鎖済み、モード不一致、I/O 失敗時は FileError。途中まで書き込んだ内容は残ることがある。

**サンプルコード**

```basic
import files

func main()
    let handle = files.open("example.bin", "wb")
    files.write(handle, b"AB")
    files.write(handle, b"C")
    files.close(handle)
    print(decode(files.read_bytes("example.bin")))
endfunc
```

**サンプルコードの実行結果**

```text
ABC
```

### `files.read_line`

**関数名**　`read_line`

**モジュール名**　`files`

**関数の書式**

```text
files.read_line(handle: files.File) -> str?
```

**引数**

- `handle` — 読み取り用に開いたハンドル。

**戻り値**　UTF-8 の1行。空行は空文字列、EOF は `null`。

**機能説明**　行末の LF または CRLF を除く。改行のない最終行も返す。ファイル位置は `files.read` と共有する。不正な UTF-8 は `ValueError`、閉じたハンドルや書き込み用ハンドルは `FileError`。

**サンプルコード**

```basic
import files

func main()
    files.write_text("items.txt", "りんご\r\n")
    with f = files.open("items.txt", "rb")
        print(files.read_line(f) ?? "EOF")
        print(files.read_line(f) ?? "EOF")
    endwith
endfunc
```

**サンプルコードの実行結果**

```text
りんご
EOF
```

### `files.lines`

**関数名**　`lines`

**モジュール名**　`files`

**関数の書式**

```text
files.lines(path: str) -> stream[str]
```

**引数**

- `path` — 読み込むファイルのパス。

**戻り値**　UTF-8 の行を順に返すストリーム。

**機能説明**　最初の反復でファイルを開く。行末は `files.read_line` と同じ規則で除く。全行をためずに読み、反復の終了時に閉じる。途中で抜けたときや例外時も閉じる。

**サンプルコード**

```basic
import files

func main()
    files.write_text("items.txt", "りんご\nみかん")
    for line in files.lines("items.txt")
        print(line)
    next
endfunc
```

**サンプルコードの実行結果**

```text
りんご
みかん
```

### `files.size`

**関数名**　`size`

**モジュール名**　`files`

**関数の書式**

```text
files.size(path: str) -> int
```

**引数**

- `path` — サイズを調べるファイルのパス。

**戻り値**　ファイルのバイト数。

**機能説明**　リンクの場合は参照先を調べる。ファイルが存在しない場合やディレクトリを指定した場合は `FileError`。

**サンプルコード**

```basic
import files

func main()
    files.write_text("size.txt", "猫")
    print(files.size("size.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
3
```

### `files.copy`

**関数名**　`copy`

**モジュール名**　`files`

**関数の書式**

```text
files.copy(source: str, destination: str)
```

**引数**

- `source` — コピー元のファイルのパス。
- `destination` — 新しく作るファイルのパス。

**戻り値**　なし。

**機能説明**　ファイルの内容を複製する。コピー元がリンクなら参照先の内容を読む。宛先が存在すれば `FileError` とし、既存の内容を変更しない。

**サンプルコード**

```basic
import files

func main()
    files.write_text("source.txt", "原本")
    files.copy("source.txt", "backup.txt")
    print(files.read_text("backup.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
原本
```

### `files.rename`

**関数名**　`rename`

**モジュール名**　`files`

**関数の書式**

```text
files.rename(source: str, destination: str)
```

**引数**

- `source` — 移動元のパス。
- `destination` — 移動先の新しいパス。

**戻り値**　なし。

**機能説明**　同じファイルシステム内でファイルを移動する。リンクの場合はリンク自体を移す。宛先が存在すれば `FileError` とし、上書きしない。

**サンプルコード**

```basic
import files

func main()
    files.write_text("draft.txt", "確定")
    files.rename("draft.txt", "final.txt")
    print(files.read_text("final.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
確定
```

### `files.remove`

**関数名**　`remove`

**モジュール名**　`files`

**関数の書式**

```text
files.remove(path: str)
```

**引数**

- `path` — 削除するファイルまたはリンクのパス。

**戻り値**　なし。

**機能説明**　リンクは参照先を残してリンク自体を削除する。存在しないパスやディレクトリ、権限不足は `FileError`。

**サンプルコード**

```basic
import files

func main()
    files.write_text("temporary.txt", "一時保存")
    files.remove("temporary.txt")
    print(files.exists("temporary.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
false
```

### `files.exists`

**関数名**　`exists`

**モジュール名**　`files`

**関数の書式**

```text
files.exists(path: str) -> bool
```

**引数**

- `path` — 存在を確認するパス。

**戻り値**　パスが存在すれば true、なければ false。

**機能説明**　シンボリックリンクは参照先を調べ、リンク切れには false を返す。権限不足などで確認できない場合は FileError。

**サンプルコード**

```basic
import files

func main()
    files.write_text("example.txt", "")
    print(files.exists("example.txt"), files.exists("missing.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
true false
```

### `files.is_dir`

**関数名**　`is_dir`

**モジュール名**　`files`

**関数の書式**

```text
files.is_dir(path: str) -> bool
```

**引数**

- `path` — ディレクトリかどうか確認するパス。

**戻り値**　参照先がディレクトリなら true。それ以外や存在しない場合は false。

**機能説明**　シンボリックリンクは参照先を調べる。権限不足などで確認できない場合は FileError。

**サンプルコード**

```basic
import files

func main()
    files.create_dir("example-dir")
    print(files.is_dir("example-dir"), files.is_dir("missing-dir"))
endfunc
```

**サンプルコードの実行結果**

```text
true false
```

### `files.list_dir`

**関数名**　`list_dir`

**モジュール名**　`files`

**関数の書式**

```text
files.list_dir(path: str) -> str[]
```

**引数**

- `path` — 列挙するディレクトリのパス。

**戻り値**　直下の項目名を Unicode コードポイント順に並べた配列。

**機能説明**　ファイルとサブディレクトリの名前を返す。`.` と `..` は含まない。パスが存在しないかディレクトリ以外の場合は FileError。UTF-8 に変換できない名前には ValueError。

**サンプルコード**

```basic
import files

func main()
    files.create_dir("example-dir")
    files.write_text("example-dir/z.txt", "")
    files.write_text("example-dir/a.txt", "")
    let names = files.list_dir("example-dir")
    print(names[0], names[1])
endfunc
```

**サンプルコードの実行結果**

```text
a.txt z.txt
```

### `files.create_dir`

**関数名**　`create_dir`

**モジュール名**　`files`

**関数の書式**

```text
files.create_dir(path: str) -> void
```

**引数**

- `path` — 新しく作成するディレクトリのパス。

**戻り値**　戻り値はない。

**機能説明**　ディレクトリを1つ作成する。親が存在しない場合や同名の項目が存在する場合は FileError。

**サンプルコード**

```basic
import files

func main()
    files.create_dir("example-dir")
    print(files.is_dir("example-dir"))
endfunc
```

**サンプルコードの実行結果**

```text
true
```

## `path`

### `path.join`

**関数名**　`join`

**モジュール名**　`path`

**関数の書式**

```text
path.join(base: str, part: str) -> str
```

**引数**

- `base` — 基準になるパス。
- `part` — 後ろに結合するパス。絶対パスならこの値が結果になる。

**戻り値**　OS のパス規則に従って結合した文字列。

**機能説明**　ファイルの存在を確認せず、相対パス中の `..` は保持する。

**サンプルコード**

```basic
import path

func main()
    print(path.join("data", "report.txt"))
endfunc
```

**サンプルコードの実行結果**

Linux での出力。区切り文字は OS によって変わる。

```text
data/report.txt
```

### `path.basename`

**関数名**　`basename`

**モジュール名**　`path`

**関数の書式**

```text
path.basename(value: str) -> str
```

**引数**

- `value` — 最後の要素を調べるパス。

**戻り値**　最後のファイル名またはディレクトリ名。該当する要素がない場合は空文字列。

**機能説明**　実行先 OS の規則に従ってパスを分解する。

**サンプルコード**

```basic
import path

func main()
    print(path.basename("data/report.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
report.txt
```

### `path.dirname`

**関数名**　`dirname`

**モジュール名**　`path`

**関数の書式**

```text
path.dirname(value: str) -> str
```

**引数**

- `value` — 親を調べるパス。

**戻り値**　親ディレクトリ部分。ファイル名だけなら `.`。ルートならルート自身。

**機能説明**　実行先 OS の規則に従って親部分を返す。

**サンプルコード**

```basic
import path

func main()
    print(path.dirname("data/report.txt"), path.dirname("report.txt"))
endfunc
```

**サンプルコードの実行結果**

```text
data .
```

### `path.extension`

**関数名**　`extension`

**モジュール名**　`path`

**関数の書式**

```text
path.extension(value: str) -> str?
```

**引数**

- `value` — 拡張子を調べるパス。

**戻り値**　最後の拡張子からドットを除いた文字列。拡張子がなければ null。

**機能説明**　複数のドットがある名前では最後の拡張子を返す。`.gitignore` や末尾がドットだけの名前には null を返す。

**サンプルコード**

```basic
import path

func main()
    print(path.extension("archive.tar.gz"), path.extension(".gitignore"), path.extension("report."))
endfunc
```

**サンプルコードの実行結果**

```text
gz null null
```

### `path.is_absolute`

**関数名**　`is_absolute`

**モジュール名**　`path`

**関数の書式**

```text
path.is_absolute(value: str) -> bool
```

**引数**

- `value` — 絶対パスか判定するパス。

**戻り値**　絶対パスなら true、それ以外は false。

**機能説明**　ファイルシステムを照会せず、実行先 OS の規則で判定する。

**サンプルコード**

```basic
import path

func main()
    print(path.is_absolute("/tmp"), path.is_absolute("report.txt"))
endfunc
```

**サンプルコードの実行結果**

Linux での出力。絶対パスの規則は OS によって変わる。

```text
true false
```

## `env`

### `env.get`

**関数名**　`get`

**モジュール名**　`env`

**関数の書式**

```text
env.get(name: str) -> str?
```

**引数**

- `name` — 取得する環境変数名。

**戻り値**　設定済みの文字列。未設定は null、空の設定値は空文字列。

**機能説明**　実行時の環境変数を調べる。

**サンプルコード**

```basic
import env
import string

func main()
    env.unset("XBN_REF_EXAMPLE")
    print(env.get("XBN_REF_EXAMPLE"))
    env.set("XBN_REF_EXAMPLE", "")
    print(string.len(env.get("XBN_REF_EXAMPLE") ?? "missing"))
endfunc
```

**サンプルコードの実行結果**

```text
null
0
```

### `env.set`

**関数名**　`set`

**モジュール名**　`env`

**関数の書式**

```text
env.set(name: str, value: str) -> void
```

**引数**

- `name` — 設定する環境変数名。空や `=`、NUL を含む名前は不可。
- `value` — 設定する値。空文字列は可、NUL を含む値は不可。

**戻り値**　戻り値はない。

**機能説明**　XBN から見える値を設定し、system.run() で起動する子プロセスに引き継ぐ。不正な名前や値には ValueError。

**サンプルコード**

```basic
import env

func main()
    env.set("XBN_REF_EXAMPLE", "demo")
    print(env.get("XBN_REF_EXAMPLE"))
endfunc
```

**サンプルコードの実行結果**

```text
demo
```

### `env.unset`

**関数名**　`unset`

**モジュール名**　`env`

**関数の書式**

```text
env.unset(name: str) -> void
```

**引数**

- `name` — 削除する環境変数名。空や `=`、NUL を含む名前は不可。

**戻り値**　戻り値はない。

**機能説明**　変数の設定を取り除く。未設定の場合も正常終了し、以降の子プロセスにも設定を渡さない。

**サンプルコード**

```basic
import env

func main()
    env.set("XBN_REF_EXAMPLE", "demo")
    env.unset("XBN_REF_EXAMPLE")
    print(env.get("XBN_REF_EXAMPLE"))
endfunc
```

**サンプルコードの実行結果**

```text
null
```

### `env.args`

**関数名**　`args`

**モジュール名**　`env`

**関数の書式**

```text
env.args() -> str[]
```

**引数**

- なし。

**戻り値**　実行ファイル名を除いたコマンドライン引数の配列。引数がなければ空配列。

**機能説明**　引数を渡された順に返す。呼び出しごとに新しい配列を作る。

**サンプルコード**

```basic
import env

func main()
    let values = env.args()
    print(len(values), values[0], values[1])
endfunc
```

**サンプルコードの実行結果**

実行ファイルに `one` と `two words` の2引数を渡す。

```text
2 one two words
```

## `json`

### `json.decode`

**関数の書式**　`json.decode[T](text: str) -> T`

JSON 文字列を指定した型の値として返す。必須のキーがない場合、値が `null` の場合、型が合わない場合は対象の位置を示す `ValueError` を送出する。Optional のキーは省略でき、値に `null` も指定できる。未知のキーは無視する。コンストラクターまたは非公開フィールドを持つ型は、入れ子でも指定できない。

```basic
import json

func main()
    let counts = json.decode[int[]]("[2,3]")
    print(counts[0] + counts[1])
endfunc
```

出力は `5`。

### `json.encode`

**関数の書式**　`json.encode(value: T) -> str`

値の静的な型から JSON 文字列を生成する。構造体のフィールド名をキーに使い、Optional の値が `null` のときもキーを出力する。非公開フィールドのある型は、入れ子でも変換できない。公開フィールドだけの型は、コンストラクターがあっても変換できる。非有限の浮動小数点数は `ValueError` になる。

```basic
import json

func main()
    print(json.encode([true, false]))
endfunc
```

ジェネリック構造体でも、JSON に変換するのはフィールドだけである。メソッドやプロパティの値は出力しない。

出力は `[true,false]`。構造体の例と対応型は[標準ライブラリ仕様の JSON](XBN-STANDARD-LIBRARY.md#27-json--json)を参照。

### `json.parse`

**関数名**　`parse`

**モジュール名**　`json`

**関数の書式**

```text
json.parse(text: str) -> json.Json
```

**引数**

- `text` — JSON 文書を含む文字列。

**戻り値**　解析済みの JSON 値。

**機能説明**　小数点と指数のない数値は int、それ以外は float として保持する。不正な構文、重複キー、範囲外の整数、非有限になる数値には ValueError。

**サンプルコード**

```basic
import json

func main()
    let value = json.parse("""{"id":9007199254740993}""")
    print(json.as_int(value["id"]))
endfunc
```

**サンプルコードの実行結果**

```text
9007199254740993
```

### `json.stringify`

**関数名**　`stringify`

**モジュール名**　`json`

**関数の書式**

```text
json.stringify(value: json.Json) -> str
```

**引数**

- `value` — JSON テキストに変換する値。

**戻り値**　JSON として読み直せる文字列。

**機能説明**　値を余分な空白のない JSON に変換する。オブジェクトのキーは辞書順に出力する。

**サンプルコード**

```basic
import json

func main()
    let value = json.parse("""{ "z": 2, "a": 1 }""")
    print(json.stringify(value))
endfunc
```

**サンプルコードの実行結果**

```text
{"a":1,"z":2}
```

### `json.null`

**関数名**　`null`

**モジュール名**　`json`

**関数の書式**

```text
json.null() -> json.Json
```

**引数**

- なし。

**戻り値**　指定した種類の JSON 値。

**機能説明**　JSON の null を生成する。

**サンプルコード**

```basic
import json

func main()
    print(json.stringify(json.null()))
endfunc
```

**サンプルコードの実行結果**

```text
null
```

### `json.bool`

**関数名**　`bool`

**モジュール名**　`json`

**関数の書式**

```text
json.bool(value: bool) -> json.Json
```

**引数**

- `value` — 変換する bool の値。

**戻り値**　指定した種類の JSON 値。

**機能説明**　XBN の真偽値から JSON の真偽値を作る。

**サンプルコード**

```basic
import json

func main()
    print(json.stringify(json.bool(true)))
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `json.number`

**関数名**　`number`

**モジュール名**　`json`

**関数の書式**

```text
json.number(value: int) -> json.Json
json.number(value: float) -> json.Json
```

**引数**

- `value` — 変換する int | float の値。

**戻り値**　指定した種類の JSON 値。

**機能説明**　int と float を区別して保持する。NaN や無限大には ValueError。

**サンプルコード**

```basic
import json

func main()
    print(json.stringify(json.number(12)))
endfunc
```

**サンプルコードの実行結果**

```text
12
```

### `json.string`

**関数名**　`str`

**モジュール名**　`json`

**関数の書式**

```text
json.string(value: str) -> json.Json
```

**引数**

- `value` — 変換する str の値。

**戻り値**　指定した種類の JSON 値。

**機能説明**　XBN の文字列から JSON 文字列を作る。

**サンプルコード**

```basic
import json

func main()
    print(json.stringify(json.string("日本語")))
endfunc
```

**サンプルコードの実行結果**

```text
"日本語"
```

### `json.array`

**関数名**　`array`

**モジュール名**　`json`

**関数の書式**

```text
json.array() -> json.Json
```

**引数**

- なし。

**戻り値**　指定した種類の JSON 値。

**機能説明**　新しい空配列を作る。json.append() で要素を追加できる。

**サンプルコード**

```basic
import json

func main()
    print(json.stringify(json.array()))
endfunc
```

**サンプルコードの実行結果**

```text
[]
```

### `json.object`

**関数名**　`object`

**モジュール名**　`json`

**関数の書式**

```text
json.object() -> json.Json
```

**引数**

- なし。

**戻り値**　指定した種類の JSON 値。

**機能説明**　新しい空オブジェクトを作る。json.set() でキーと値を設定できる。

**サンプルコード**

```basic
import json

func main()
    print(json.stringify(json.object()))
endfunc
```

**サンプルコードの実行結果**

```text
{}
```

### `json.as_int`

**関数名**　`as_int`

**モジュール名**　`json`

**関数の書式**

```text
json.as_int(value: json.Json) -> int
```

**引数**

- `value` — 中身を取得する JSON 値。

**戻り値**　取り出した int の値。

**機能説明**　int として保持された数値を取り出す。float として保持されている数値を含め、他の種類には ValueError。

**サンプルコード**

```basic
import json

func main()
    print(json.as_int(json.parse("9007199254740993")))
endfunc
```

**サンプルコードの実行結果**

```text
9007199254740993
```

### `json.as_float`

**関数名**　`as_float`

**モジュール名**　`json`

**関数の書式**

```text
json.as_float(value: json.Json) -> float
```

**引数**

- `value` — 中身を取得する JSON 値。

**戻り値**　取り出した float の値。

**機能説明**　int と float の両方を受け付ける。`int` は `float` に変換する。この変換では丸めることがある。数値以外には `ValueError` を送出する。

**サンプルコード**

```basic
import json

func main()
    print(json.as_float(json.parse("3e0")))
endfunc
```

**サンプルコードの実行結果**

```text
3.0
```

### `json.as_string`

**関数名**　`as_string`

**モジュール名**　`json`

**関数の書式**

```text
json.as_string(value: json.Json) -> str
```

**引数**

- `value` — 中身を取得する JSON 値。

**戻り値**　取り出した str の値。

**機能説明**　JSON の文字列を取り出す。文字列以外には ValueError。

**サンプルコード**

```basic
import json

func main()
    print(json.as_string(json.string("Aya")))
endfunc
```

**サンプルコードの実行結果**

```text
Aya
```

### `json.as_bool`

**関数名**　`as_bool`

**モジュール名**　`json`

**関数の書式**

```text
json.as_bool(value: json.Json) -> bool
```

**引数**

- `value` — 中身を取得する JSON 値。

**戻り値**　取り出した bool の値。

**機能説明**　JSON の真偽値を取り出す。真偽値以外には ValueError。

**サンプルコード**

```basic
import json

func main()
    print(json.as_bool(json.bool(true)))
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `json.set`

**関数名**　`set`

**モジュール名**　`json`

**関数の書式**

```text
json.set(target: json.Json, key: str, value: json.Json) -> void
json.set(target: json.Json, index: int, value: json.Json) -> void
```

**引数**

- `target` — 更新するオブジェクトまたは配列。
- `key` — オブジェクトで追加・置換するキー。
- `index` — 配列で置換する既存要素の0始まりの位置。
- `value` — 保存する JSON 値。

**戻り値**　戻り値はない。

**機能説明**　値のスナップショットを保存する。オブジェクトは既存キーを置換する。配列の範囲外は IndexError、対象の種類と添字の不一致は ValueError。

**サンプルコード**

```basic
import json

func main()
    let value = json.object()
    json.set(value, "name", json.string("Aya"))
    print(json.stringify(value))
endfunc
```

**サンプルコードの実行結果**

```text
{"name":"Aya"}
```

### `json.append`

**関数名**　`append`

**モジュール名**　`json`

**関数の書式**

```text
json.append(target: json.Json, value: json.Json) -> void
```

**引数**

- `target` — 追記先の JSON 配列。
- `value` — 追加する JSON 値。

**戻り値**　戻り値はない。

**機能説明**　値のスナップショットを配列の末尾に追加する。対象が配列でなければ ValueError。

**サンプルコード**

```basic
import json

func main()
    let list = json.array()
    json.append(list, json.number(7))
    json.append(list, json.null())
    print(json.stringify(list))
endfunc
```

**サンプルコードの実行結果**

```text
[7,null]
```

## `base64`

### `base64.encode`

**関数名**　`encode`

**モジュール名**　`base64`

**関数の書式**

```text
base64.encode(data: bytes) -> str
```

**引数**

- `data` — 変換するバイト列。

**戻り値**　標準 Base64 形式の文字列。空のバイト列なら空文字列。

**機能説明**　入力を3バイトずつ4文字に変換する。末尾が1バイトなら `==`、2バイトなら `=` を付ける。改行は入れない。

**サンプルコード**

```basic
import base64

func main()
    print(base64.encode(b"Hi"))
endfunc
```

**サンプルコードの実行結果**

```text
SGk=
```

### `base64.decode`

**関数名**　`decode`

**モジュール名**　`base64`

**関数の書式**

```text
base64.decode(text: str) -> bytes
```

**引数**

- `text` — 標準 Base64 形式の文字列。

**戻り値**　復元した新しいバイト列。空文字列なら空のバイト列。

**機能説明**　空白や改行を読み飛ばさない。標準形式でない入力には `ValueError` を送出する。[受け付ける形式](XBN-STANDARD-LIBRARY.md#215-base64--バイト列と-base64-文字列の変換)

**サンプルコード**

```basic
import base64

func main()
    let data = base64.decode("SGk=")
    print(decode(data))
endfunc
```

**サンプルコードの実行結果**

```text
Hi
```

## `url`

### `url.Url`

`url.Url` は URL の解析結果を表す構造体。[`url.parse`](#urlparse) で取得する。各フィールドは読み取り専用で、値の代入はできない。

| フィールド名 | 型 | 内容 | 値の例 |
| --- | --- | --- | --- |
| `scheme` | `str` | 通信方式。小文字の `http` または `https` | `"https"` |
| `host` | `str` | ホスト名または IP アドレス | `"example.org"` |
| `port` | `int?` | 明示したポート番号 | `443` |
| `path` | `str` | 接続先のパス | `"/search"` |
| `query` | `str?` | `?` に続く問い合わせ文字列 | `"q=A%2BB"` |
| `fragment` | `str?` | `#` に続く文書内の参照先 | `"top"` |

型の末尾の `?` は、値がなければ `null` となる Optional を表す。

- `port` を省略すると `null` を返す。HTTP の `80` や HTTPS の `443` も明示すれば値を保持する。
- `query` と `fragment` を省略すると `null` を返す。区切り記号だけを書いた場合は空文字列を返す。
- パスを省略すると `path` は `"/"` になる。
- ホスト名は小文字になる。IPv6 には角括弧が付き、たとえば `"[::1]"` になる。国際化ドメイン名は ASCII 表記で返す。
- `path`、`query`、`fragment` はパーセント符号化された状態を保持する。ただしパスの `.` と `..` は正規化で解決する。

**サンプルコード**

```basic
import url

func main()
    let page: url.Url = url.parse("https://example.org:443/search?q=A%2BB#top")
    print(page.scheme)
    print(page.host)
    print(page.port)
    print(page.path)
    print(page.query)
    print(page.fragment)
endfunc
```

**サンプルコードの実行結果**

```text
https
example.org
443
/search
q=A%2BB
top
```

### `url.parse`

**関数名**　`parse`

**モジュール名**　`url`

**関数の書式**

```text
url.parse(text: str) -> url.Url
```

**引数**

- `text` — HTTP・HTTPS の絶対 URL。

**戻り値**　[`url.Url`](#urlurl) 型の解析結果。

**機能説明**　通信せずに URL を分解する。詳細は[フィールドと入力条件](XBN-STANDARD-LIBRARY.md#216-url--url-の解析と構成要素の変換)を参照。

**サンプルコード**

```basic
import url

func main()
    let page = url.parse("https://example.org:443/search?q=A%2BB")
    print(page.host, page.port ?? 0, page.query ?? "")
endfunc
```

**サンプルコードの実行結果**

```text
example.org 443 q=A%2BB
```

### `url.escape`

**関数名**　`escape`

**モジュール名**　`url`

**関数の書式**

```text
url.escape(text: str) -> str
```

**引数**

- `text` — クエリの値など、URL の1要素として扱う文字列。

**戻り値**　パーセント符号化した文字列。

**機能説明**　クエリを組み立てるときは、区切り記号をこの関数に渡さず、値だけを符号化する。空白は `%20`、`+` は `%2B` になる。値が `.` または `..` だけの場合、パスに連結すると URL の正規化で消える。

**サンプルコード**

```basic
import url

func main()
    print("q=" + url.escape("A+B & 日本"))
endfunc
```

**サンプルコードの実行結果**

```text
q=A%2BB%20%26%20%E6%97%A5%E6%9C%AC
```

### `url.unescape`

**関数名**　`unescape`

**モジュール名**　`url`

**関数の書式**

```text
url.unescape(text: str) -> str
```

**引数**

- `text` — パーセント符号化された文字列。

**戻り値**　一度だけ復号した UTF-8 文字列。

**機能説明**　リテラルの `+` はそのまま残す。不正な `%HH` や不正な UTF-8 には `ValueError` を送出する。

**サンプルコード**

```basic
import url

func main()
    print(url.unescape("C++%20%252F"))
endfunc
```

**サンプルコードの実行結果**

```text
C++ %2F
```

## `regex`

### `regex.compile`

**関数名**　`compile`

**モジュール名**　`regex`

**関数の書式**

```text
regex.compile(pattern: str) -> regex.Regex
```

**引数**

- `pattern` — 正規表現を表す文字列。

**戻り値**　コンパイル済みの正規表現。

**機能説明**　同じ正規表現を `is_match` や `find` で繰り返し使える。不正なパターンを渡すと、`compile` の呼び出し位置で `ValueError` が発生する。

**サンプルコード**

```basic
import regex

func main()
    let digits: regex.Regex = regex.compile("[0-9]+")
    print(regex.is_match(digits, "id=42"))
    print(regex.find(digits, "id=7"))
endfunc
```

**サンプルコードの実行結果**

```text
true
7
```

### `regex.is_match`

**関数名**　`is_match`

**モジュール名**　`regex`

**関数の書式**

```text
regex.is_match(pattern: str, text: str) -> bool
regex.is_match(pattern: regex.Regex, text: str) -> bool
```

**引数**

- `pattern` — 文字列または `regex.compile` の戻り値。
- `text` — 検索対象の文字列。

**戻り値**　一致があれば true、なければ false。

**機能説明**　文字列のどこかにパターンが一致するか調べる。不正なパターンには ValueError。

**サンプルコード**

```basic
import regex

func main()
    print(regex.is_match("[0-9]+", "id=42"), regex.is_match("^[0-9]+$", "id=42"))
endfunc
```

**サンプルコードの実行結果**

```text
true false
```

### `regex.find`

**関数名**　`find`

**モジュール名**　`regex`

**関数の書式**

```text
regex.find(pattern: str, text: str) -> str?
regex.find(pattern: regex.Regex, text: str) -> str?
```

**引数**

- `pattern` — 文字列または `regex.compile` の戻り値。
- `text` — 検索対象の文字列。

**戻り値**　最初のマッチ部分。一致なしは null、長さゼロの一致は空文字列。

**機能説明**　先頭に近い位置を優先し、同じ位置では選択肢 `|` の左側を優先する。不正なパターンには ValueError。

**サンプルコード**

```basic
import regex
import string

func main()
    print(regex.find("[0-9]+", "id=42"), regex.find("z", "abc"))
    print(string.len(regex.find("a*", "x") ?? "none"))
endfunc
```

**サンプルコードの実行結果**

```text
42 null
0
```

### `regex.find_all`

**関数名**　`find_all`

**モジュール名**　`regex`

**関数の書式**

```text
regex.find_all(pattern: str, text: str) -> str[]
regex.find_all(pattern: regex.Regex, text: str) -> str[]
```

**引数**

- `pattern` — 文字列または `regex.compile` の戻り値。
- `text` — 検索対象の文字列。

**戻り値**　一致した文字列の配列。一致がなければ空配列。

**機能説明**　最初の一致を選ぶ順序は `find` と同じ。重ならない一致を順に返す。 不正なパターンでは `ValueError` が発生する。長さゼロの一致は[標準ライブラリ仕様の検索規則](XBN-STANDARD-LIBRARY.md#26-regex--正規表現)に従う。

**サンプルコード**

```basic
import regex
import string

func main()
    print(string.join(regex.find_all("#[0-9]+", "受付 #123、発送 #456"), ", "))
endfunc
```

**サンプルコードの実行結果**

```text
#123, #456
```

### `regex.replace`

**関数名**　`replace`

**モジュール名**　`regex`

**関数の書式**

```text
regex.replace(pattern: str, text: str, replacement: str) -> str
regex.replace(pattern: regex.Regex, text: str, replacement: str) -> str
```

**引数**

- `pattern` — 文字列または `regex.compile` の戻り値。
- `text` — 検索対象の文字列。
- `replacement` — 各一致の代わりに挿入する文字列。

**戻り値**　すべての一致を置き換えた文字列。一致がなければ元の文字列。

**機能説明**　置換文字列の `$1` やバックスラッシュに特別な意味はない。 不正なパターンでは `ValueError` が発生する。長さゼロの一致は[標準ライブラリ仕様の検索規則](XBN-STANDARD-LIBRARY.md#26-regex--正規表現)に従う。

**サンプルコード**

```basic
import regex

func main()
    print(regex.replace("[0-9]+", "受付 #123、発送 #456", "***"))
endfunc
```

**サンプルコードの実行結果**

```text
受付 #***、発送 #***
```

### `regex.split`

**関数名**　`split`

**モジュール名**　`regex`

**関数の書式**

```text
regex.split(pattern: str, text: str) -> str[]
regex.split(pattern: regex.Regex, text: str) -> str[]
```

**引数**

- `pattern` — 文字列または `regex.compile` の戻り値。
- `text` — 検索対象の文字列。

**戻り値**　一致部分で区切った文字列の配列。一致がなければ元の文字列だけを返す。

**機能説明**　先頭・末尾の区切りや連続した区切りで生じた空要素も残す。 不正なパターンでは `ValueError` が発生する。長さゼロの一致は[標準ライブラリ仕様の検索規則](XBN-STANDARD-LIBRARY.md#26-regex--正規表現)に従う。

**サンプルコード**

```basic
import regex
import string

func main()
    print(string.join(regex.split("[,;]", "赤,青;緑"), " / "))
endfunc
```

**サンプルコードの実行結果**

```text
赤 / 青 / 緑
```

## `system`

### `system.os`

**関数名**　`os`

**モジュール名**　`system`

**関数の書式**

```text
system.os() -> str
```

**引数**

- なし。

**戻り値**　実行中の OS を示す `linux`、`windows`、`macos` のいずれか。

**機能説明**　実行先 OS を調べる。

**サンプルコード**

```basic
import system

func main()
    print(system.os())
endfunc
```

**サンプルコードの実行結果**

Linux での出力。

```text
linux
```

### `system.monotonic_ns`

**関数名**　`monotonic_ns`

**モジュール名**　`system`

**関数の書式**

```text
system.monotonic_ns() -> int
```

**引数**

- なし。

**戻り値**　プログラム起動を基準にしたナノ秒単位の経過時間。

**機能説明**　時刻調整の影響で逆戻りしない単調時計を読み取る。前後の差で経過時間を計測できる。

**サンプルコード**

```basic
import system

func main()
    let start = system.monotonic_ns()
    let finish = system.monotonic_ns()
    print(finish >= start)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `system.sleep`

**関数名**　`sleep`

**モジュール名**　`system`

**関数の書式**

```text
system.sleep(seconds: float) -> void
```

**引数**

- `seconds` — 待ち時間を秒単位で指定する。小数秒も使える。

**戻り値**　なし。

**機能説明**　呼び出したスレッドだけを指定した秒数以上休止する。0 秒なら待たずに戻る。OS の負荷やタイマーの精度によっては、指定より長く待つ。負数、NaN、無限大、2 の 64 乗以上の秒数では `ValueError` を送出する。

**サンプルコード**

```basic
import system

func main()
    print("開始")
    system.sleep(seconds=0.5)
    print("終了")
endfunc
```

**サンプルコードの実行結果**

```text
開始
終了
```

### `system.exit`

**関数名**　`exit`

**モジュール名**　`system`

**関数の書式**

```text
system.exit(code: int, now: bool = false) -> void
```

**引数**

- `code` — 0〜255のプロセス終了コード。
- `now` — `true` なら直ちに終了する。既定値は `false`。

**戻り値**　戻り値はなく、呼び出し元に戻らない。

**機能説明**　範囲外の終了コードには `ValueError` を送出する。`now` が `false` の場合、呼び出し元を含めて `finally` と `with` の後始末を内側から順に実行する。`catch` は終了要求を捕捉しない。`finally` から例外が伝播すると、終了要求を取り消す。`now` が `true` の場合は後始末を実行しない。

**サンプルコード**

```basic
import system

func main()
    try
        system.exit(7)
    finally
        print("cleanup")
    endtry
endfunc
```

**サンプルコードの実行結果**

終了コードは `7`。

```text
cleanup
```

`system.exit(7, now=true)` に変えると、何も表示せず終了コード `7` で終わる。

### `system.run`

**関数名**　`run`

**モジュール名**　`system`

**関数の書式**

```text
system.run(program: str, args: str[]) -> system.ProcessResult
system.run(program: str, args: str[], input: bytes) -> system.ProcessResult
```

**引数**

- `program` — 起動する実行ファイル名またはパス。
- `args` — 実行ファイル名を含まない引数配列。空でもよい。
- `input` — 省略可能。子プロセスの標準入力に送るバイト列。省略するとすぐに EOF を渡す。

**戻り値**　`exit_code: int?`、`stdout: bytes`、`stderr: bytes` を持つ結果。取得不能な終了コードは null。

**機能説明**　シェルを介さず引数を渡し、子プロセスの終了を待つ。非ゼロ終了も結果として返り、起動や入出力に失敗すると ProcessError を送出する。

**サンプルコード**

```basic
import system

func main()
    let result = system.run("cat", [], b"hello")
    print(result.exit_code, decode(result.stdout), len(result.stderr))
endfunc
```

**サンプルコードの実行結果**

`cat` が利用できる Linux での出力。

```text
0 hello 0
```

## `http`

### HTTP の設定・応答とサンプルの準備

`http.Options` の `timeout` は秒単位の正の有限値で、接続からリダイレクト・本文受信までの全体に適用する。不正な設定には `ValueError`。HTTPS では TLS 証明書を検証する。GET のリダイレクトでスキーム、ホスト、ポートのどれかが変わると指定ヘッダーを外し、後続で元の接続先へ戻っても復元しない。

`http.Response` のフィールドは次のとおり。

| フィールド | 内容 |
| --- | --- |
| `status: int` | HTTP ステータスコード |
| `headers: dict[str, str[]]` | 小文字のヘッダー名と、受信順の値の配列 |
| `body_bytes: bytes` | 受信した本文のバイト列 |

テキストとして読むときは `decode(response.body_bytes)` を使う。空の本文なら空文字列を返す。不正な UTF-8 でも受信は成功し、`decode` が `ValueError` を送出する。

通信例を試すときは、先に次の Python 3 コードを `server.py` に保存して `python3 server.py` で起動する。例はループバックのポート8000を使う。

```python
from http.server import BaseHTTPRequestHandler, HTTPServer


class Handler(BaseHTTPRequestHandler):
    def reply(self):
        size = int(self.headers.get("Content-Length", "0"))
        request = self.rfile.read(size)
        response = self.command.encode()
        if self.command in {"POST", "PUT", "PATCH"}:
            response += b":" + request
        self.send_response(200)
        self.send_header("Content-Length", str(len(response)))
        self.end_headers()
        self.wfile.write(response)

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = reply


with HTTPServer(("127.0.0.1", 8000), Handler) as server:
    server.serve_forever()
```


### `http.request_options`

**関数名**　`request_options`

**モジュール名**　`http`

**関数の書式**

```text
http.request_options() -> http.Options
http.request_options(timeout: float) -> http.Options
http.request_options(timeout: float, headers: dict[str, str]) -> http.Options
```

**引数**

- `timeout`: リクエスト全体のタイムアウト（秒）。省略すると30.0秒。
- `headers`: リクエストヘッダーの辞書。`timeout` の後に指定する。省略すると呼び出しごとに新しい空の辞書を作る。

**戻り値**　`timeout: float` と `headers: dict[str, str]` を持つ新しい設定値。

**機能説明**　作成後は `options.timeout` と `options.headers` に再代入できない。渡した辞書と `options.headers` は同じ辞書を指す。どちらからも要素を更新でき、次のリクエストは更新後のヘッダーを使う。HTTP 関数はリクエスト時に設定を検査する。

**サンプルコード**

```basic
import http

func main()
    let defaults = http.request_options()
    let quick = http.request_options(timeout=10.0)
    let custom = http.request_options(timeout=5.0, headers={"Accept": "application/json"})
    print(defaults.timeout, len(defaults.headers))
    print(quick.timeout, len(quick.headers))
    print(custom.timeout, custom.headers["Accept"])
endfunc
```

**サンプルコードの実行結果**

```text
30.0 0
10.0 0
5.0 application/json
```

### `http.get`

**関数名**　`get`

**モジュール名**　`http`

**関数の書式**

```text
http.get(url: str) -> http.Response
http.get(url: str, options: http.Options) -> http.Response
```

**引数**

- `url` — 送信先の HTTP または HTTPS URL。
- `options` — 省略可能。タイムアウトとリクエストヘッダーを指定する。

**戻り値**　ステータス、ヘッダー、本文のバイト列を持つ `http.Response`。

**機能説明**　GET を同期で送信する。対象のリダイレクトを最大10回追跡する。HTTPS から HTTP へのリダイレクトや上限超過には NetworkError。 HTTP エラーのステータスも応答として返し、通信失敗や期限切れには NetworkError を送出する。

**サンプルコード**

```basic
import http

func main()
    let response = http.get("http://127.0.0.1:8000/")
    print(response.status, decode(response.body_bytes))
endfunc
```

**サンプルコードの実行結果**

このモジュール冒頭のローカルサーバーを起動して実行する。

```text
200 GET
```

### `http.post`

**関数名**　`post`

**モジュール名**　`http`

**関数の書式**

```text
http.post(url: str, body: str) -> http.Response
http.post(url: str, body: str, options: http.Options) -> http.Response
http.post(url: str, body: bytes) -> http.Response
http.post(url: str, body: bytes, options: http.Options) -> http.Response
```

**引数**

- `url` — 送信先の HTTP または HTTPS URL。
- `body` — 送信する本文。str は UTF-8、bytes はそのまま送る。
- `options` — 省略可能。タイムアウトとリクエストヘッダーを指定する。

**戻り値**　ステータス、ヘッダー、本文のバイト列を持つ `http.Response`。

**機能説明**　POST を同期で送信する。リダイレクトは追跡せず、その応答を返す。 HTTP エラーのステータスも応答として返し、通信失敗や期限切れには NetworkError を送出する。

**サンプルコード**

```basic
import http

func main()
    let response = http.post("http://127.0.0.1:8000/", "hello")
    print(response.status, decode(response.body_bytes))
endfunc
```

**サンプルコードの実行結果**

このモジュール冒頭のローカルサーバーを起動して実行する。

```text
200 POST:hello
```

### `http.put`

**関数名**　`put`

**モジュール名**　`http`

**関数の書式**

```text
http.put(url: str, body: str) -> http.Response
http.put(url: str, body: str, options: http.Options) -> http.Response
http.put(url: str, body: bytes) -> http.Response
http.put(url: str, body: bytes, options: http.Options) -> http.Response
```

**引数**

- `url` — 送信先の HTTP または HTTPS URL。
- `body` — 送信する本文。str は UTF-8、bytes はそのまま送る。
- `options` — 省略可能。タイムアウトとリクエストヘッダーを指定する。

**戻り値**　ステータス、ヘッダー、本文のバイト列を持つ `http.Response`。

**機能説明**　PUT を同期で送信する。リダイレクトは追跡せず、その応答を返す。 HTTP エラーのステータスも応答として返し、通信失敗や期限切れには NetworkError を送出する。

**サンプルコード**

```basic
import http

func main()
    let response = http.put("http://127.0.0.1:8000/", b"hello")
    print(response.status, decode(response.body_bytes))
endfunc
```

**サンプルコードの実行結果**

このモジュール冒頭のローカルサーバーを起動して実行する。

```text
200 PUT:hello
```

### `http.patch`

**関数名**　`patch`

**モジュール名**　`http`

**関数の書式**

```text
http.patch(url: str, body: str) -> http.Response
http.patch(url: str, body: str, options: http.Options) -> http.Response
http.patch(url: str, body: bytes) -> http.Response
http.patch(url: str, body: bytes, options: http.Options) -> http.Response
```

**引数**

- `url` — 送信先の HTTP または HTTPS URL。
- `body` — 送信する本文。str は UTF-8、bytes はそのまま送る。
- `options` — 省略可能。タイムアウトとリクエストヘッダーを指定する。

**戻り値**　ステータス、ヘッダー、本文のバイト列を持つ `http.Response`。

**機能説明**　PATCH を同期で送信する。リダイレクトは追跡せず、その応答を返す。 HTTP エラーのステータスも応答として返し、通信失敗や期限切れには NetworkError を送出する。

**サンプルコード**

```basic
import http

func main()
    let response = http.patch("http://127.0.0.1:8000/", "hello")
    print(response.status, decode(response.body_bytes))
endfunc
```

**サンプルコードの実行結果**

このモジュール冒頭のローカルサーバーを起動して実行する。

```text
200 PATCH:hello
```

### `http.delete`

**関数名**　`delete`

**モジュール名**　`http`

**関数の書式**

```text
http.delete(url: str) -> http.Response
http.delete(url: str, options: http.Options) -> http.Response
```

**引数**

- `url` — 送信先の HTTP または HTTPS URL。
- `options` — 省略可能。タイムアウトとリクエストヘッダーを指定する。

**戻り値**　ステータス、ヘッダー、本文のバイト列を持つ `http.Response`。

**機能説明**　DELETE を同期で送信する。リダイレクトは追跡せず、その応答を返す。 HTTP エラーのステータスも応答として返し、通信失敗や期限切れには NetworkError を送出する。

**サンプルコード**

```basic
import http

func main()
    let response = http.delete("http://127.0.0.1:8000/")
    print(response.status, decode(response.body_bytes))
endfunc
```

**サンプルコードの実行結果**

このモジュール冒頭のローカルサーバーを起動して実行する。

```text
200 DELETE
```

## `net`

### `net.tcp_connect`

**関数名**　`tcp_connect`

**モジュール名**　`net`

**関数の書式**

```text
net.tcp_connect(host: str, port: int) -> net.TcpStream
```

**引数**

- `host` — ホスト名または IP アドレス。
- `port` — 接続先のポート。1〜65535。範囲外は ValueError。

**戻り値**　接続済み TCP ストリーム。

**機能説明**　指定先へ同期接続する。接続に失敗すると NetworkError。

**サンプルコード**

```basic
import net

func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    let client = net.tcp_connect("127.0.0.1", net.tcp_local_port(listener))
    let peer = net.tcp_accept(listener)
    net.tcp_write(client, b"A")
    print(decode(net.tcp_read(peer, 1)))
endfunc
```

**サンプルコードの実行結果**

```text
A
```

### `net.tcp_listen`

**関数名**　`tcp_listen`

**モジュール名**　`net`

**関数の書式**

```text
net.tcp_listen(host: str, port: int) -> net.TcpListener
```

**引数**

- `host` — 待ち受けるローカルアドレス。
- `port` — ローカルポート。0〜65535。0なら OS が空きポートを割り当てる。

**戻り値**　TCP 待ち受けハンドル。

**機能説明**　指定アドレスで待ち受けを開始する。失敗時は NetworkError。

**サンプルコード**

```basic
import net

func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    print(net.tcp_local_port(listener) > 0)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `net.tcp_share`

**関数の書式**　`net.tcp_share(stream: net.TcpStream) -> net.SharedTcpStream`

**引数**　`stream` は開いているTCP接続。

**戻り値**　ワーカーの開始引数として共有できる接続。

**機能説明**　元の接続を共有型に変換する。成功後は元の `TcpStream` とその別名が閉じた状態になる。同時に読み取り1件と書き込み1件を行える。同方向の競合では待機せず `ResourceLimitError` を送出する。閉じた接続の変換では `NetworkError` を送出する。 変換時の通信設定に失敗した場合も `NetworkError` を送出し、元の状態を復元できない接続は閉じる。

共有型は `Closeable` と `ContextManager[net.SharedTcpStream]` に対応する。どの共有先から閉じても接続全体を閉じる。ワーカーの通常終了ではほかの共有先があれば接続を維持する。開始引数に含む共有接続は、ワーカーの異常終了時に閉じる。

**サンプルコード**

```basic
import net
import thread

func receive(peer: net.SharedTcpStream) -> str
    return decode(net.tcp_read(peer, 1))
endfunc

func main()
    with listener = net.tcp_listen("127.0.0.1", 0)
        with client = net.tcp_connect("127.0.0.1", net.tcp_local_port(listener))
            with peer = net.tcp_share(net.tcp_accept(listener))
                let worker = thread.spawn(receive, peer)
                net.tcp_write(client, b"A")
                print(worker.join())
            endwith
        endwith
    endwith
endfunc
```

**サンプルコードの実行結果**

```text
A
```

**制約**

- 開始引数以外のスレッド間転送、外部ライブラリの公開引数・戻り値への指定はできない。
- 半閉鎖や利用者向けのロックは提供しない。

詳細は [共有TCP接続の仕様](XBN-STANDARD-LIBRARY.md#共有-tcp-接続) と [TCPチャット](../examples/tcp-chat.xbn) を参照する。

### `net.tcp_accept`

**関数名**　`tcp_accept`

**モジュール名**　`net`

**関数の書式**

```text
net.tcp_accept(listener: net.TcpListener) -> net.TcpStream
net.tcp_accept(listener: net.TcpListener, timeout: float) -> net.TcpStream
```

**引数**

- `listener` — 接続の受け付けを行う待ち受けハンドル。
- `timeout` — 省略可能。秒単位の待機時間。有限の非負数。

**戻り値**　受け付けた接続のストリーム。

**機能説明**　接続が来るまで待つ。閉鎖済みのハンドルや受け付けの失敗には NetworkError。受け付けた接続は待ち受けを閉じた後も使える。待機時間を省略すると無期限、`0.0` は待たずに試行する。範囲外は `ValueError`、単調時計の期限切れは `TimeoutError`。時間切れ後も同じ待ち受けを利用できる。

**サンプルコード**

```basic
import net

func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    let client = net.tcp_connect("127.0.0.1", net.tcp_local_port(listener))
    let peer = net.tcp_accept(listener)
    net.tcp_close(listener)
    net.tcp_write(peer, b"A")
    print(decode(net.tcp_read(client, 1)))
endfunc
```

**サンプルコードの実行結果**

```text
A
```

### `net.tcp_local_port`

**関数名**　`tcp_local_port`

**モジュール名**　`net`

**関数の書式**

```text
net.tcp_local_port(listener: net.TcpListener) -> int
```

**引数**

- `listener` — ローカルポートを調べる待ち受けハンドル。

**戻り値**　OS が実際に割り当てたローカルポート。

**機能説明**　ポート0で待ち受けを開始した場合などに使う。閉鎖済みのハンドルや取得の失敗には NetworkError。

**サンプルコード**

```basic
import net

func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    let port = net.tcp_local_port(listener)
    print(port >= 1 and port <= 65535)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `net.tcp_read`

**関数名**　`tcp_read`

**モジュール名**　`net`

**関数の書式**

```text
net.tcp_read(stream: net.TcpStream, count: int) -> bytes
net.tcp_read(stream: net.SharedTcpStream, count: int) -> bytes
```

**引数**

- `stream` — 読み取り元の接続。
- `count` — 最大読み取りバイト数。0なら通信を待たない。負の値は ValueError。

**戻り値**　読み取ったバイト列。0バイト要求時と受信データを読み切った後の EOF は空。

**機能説明**　最大 count バイトを同期で受信する。要求したバイト数より少なく返すことがある。閉鎖済みの接続や受信失敗には NetworkError。共有型の正の読み取り要求でEOFを検出した場合は空のバイト列を返し、接続を閉じる。同時読み取りの競合は ResourceLimitError。

**サンプルコード**

```basic
import net

func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    let client = net.tcp_connect("127.0.0.1", net.tcp_local_port(listener))
    let peer = net.tcp_accept(listener)
    net.tcp_write(client, b"A")
    net.tcp_close(client)
    print(decode(net.tcp_read(peer, 1)), len(net.tcp_read(peer, 1)))
endfunc
```

**サンプルコードの実行結果**

```text
A 0
```

### `net.tcp_write`

**関数名**　`tcp_write`

**モジュール名**　`net`

**関数の書式**

```text
net.tcp_write(stream: net.TcpStream, data: bytes) -> void
net.tcp_write(stream: net.SharedTcpStream, data: bytes) -> void
```

**引数**

- `stream` — 送信先の接続。
- `data` — 送るバイト列。

**戻り値**　戻り値はない。

**機能説明**　指定された全バイトを同期で書き込む。閉鎖済みの接続や送信失敗には NetworkError。共有型の同時書き込みの競合は ResourceLimitError。送信失敗時は共有接続を閉じ、送信済みバイトは取り消さない。

**サンプルコード**

```basic
import net

func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    let client = net.tcp_connect("127.0.0.1", net.tcp_local_port(listener))
    let peer = net.tcp_accept(listener)
    net.tcp_write(client, encode("A"))
    print(decode(net.tcp_read(peer, 1)))
endfunc
```

**サンプルコードの実行結果**

```text
A
```

### `net.tcp_close`

**関数名**　`tcp_close`

**モジュール名**　`net`

**関数の書式**

```text
net.tcp_close(target: net.TcpStream) -> void
net.tcp_close(target: net.SharedTcpStream) -> void
net.tcp_close(target: net.TcpListener) -> void
```

**引数**

- `target` — 閉じる接続または待ち受けハンドル。

**戻り値**　戻り値はない。

**機能説明**　全別名で閉じた状態を共有する。再度閉じても正常終了する。待ち受けを閉じても受け付け済みの接続は使える。最後の参照がなくなった場合も自動で閉じる。共有型では別スレッドの共有先を含めて接続全体を閉じ、読み書きの待機を解除する。

**サンプルコード**

```basic
import net

func main()
    let listener = net.tcp_listen("127.0.0.1", 0)
    let shared = listener
    net.tcp_close(listener)
    try
        net.tcp_local_port(shared)
    catch err: NetworkError
        print("closed")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
closed
```

### `net.udp_bind`

**関数名**　`udp_bind`

**モジュール名**　`net`

**関数の書式**

```text
net.udp_bind(host: str, port: int) -> net.UdpSocket
```

**引数**

- `host` — 受信するローカルアドレス。
- `port` — ローカルポート。0〜65535。0なら OS が空きポートを割り当てる。

**戻り値**　バインド済み UDP ソケット。

**機能説明**　指定アドレスで UDP を利用する。失敗時は NetworkError。

**サンプルコード**

```basic
import net

func main()
    let socket = net.udp_bind("127.0.0.1", 0)
    print(net.udp_local_port(socket) > 0)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `net.udp_local_port`

**関数名**　`udp_local_port`

**モジュール名**　`net`

**関数の書式**

```text
net.udp_local_port(socket: net.UdpSocket) -> int
```

**引数**

- `socket` — ローカルポートを調べるソケット。

**戻り値**　OS が割り当てたローカルポート。

**機能説明**　ポート0でバインドした場合などに使う。閉鎖済みや取得の失敗には NetworkError。

**サンプルコード**

```basic
import net

func main()
    let socket = net.udp_bind("127.0.0.1", 0)
    let port = net.udp_local_port(socket)
    print(port >= 1 and port <= 65535)
endfunc
```

**サンプルコードの実行結果**

```text
true
```

### `net.udp_send`

**関数名**　`udp_send`

**モジュール名**　`net`

**関数の書式**

```text
net.udp_send(socket: net.UdpSocket, host: str, port: int, data: bytes) -> void
```

**引数**

- `socket` — 送信元の UDP ソケット。
- `host` — ホスト名または IP アドレス。
- `port` — 接続先のポート。1〜65535。範囲外は ValueError。
- `data` — 1個のデータグラムとして送信するバイト列。空でもよい。

**戻り値**　戻り値はない。

**機能説明**　指定先へ1個のデータグラムを送信する。閉鎖済みや送信失敗には NetworkError。

**サンプルコード**

```basic
import net

func main()
    let socket = net.udp_bind("127.0.0.1", 0)
    net.udp_send(socket, "127.0.0.1", net.udp_local_port(socket), b"A")
    let packet = net.udp_recv(socket)
    print(decode(packet.data))
endfunc
```

**サンプルコードの実行結果**

```text
A
```

### `net.udp_recv`

**関数名**　`udp_recv`

**モジュール名**　`net`

**関数の書式**

```text
net.udp_recv(socket: net.UdpSocket) -> net.Datagram
```

**引数**

- `socket` — 受信する UDP ソケット。

**戻り値**　`data: bytes`、`sender_host: str`、`sender_port: int` を持つ受信結果。

**機能説明**　1個のデータグラムを受信するまで待つ。空のデータグラムも有効。閉鎖済みや受信失敗には NetworkError。

**サンプルコード**

```basic
import net

func main()
    let socket = net.udp_bind("127.0.0.1", 0)
    let port = net.udp_local_port(socket)
    net.udp_send(socket, "127.0.0.1", port, b"")
    let packet = net.udp_recv(socket)
    print(len(packet.data), packet.sender_host, packet.sender_port == port)
endfunc
```

**サンプルコードの実行結果**

```text
0 127.0.0.1 true
```

### `net.udp_close`

**関数名**　`udp_close`

**モジュール名**　`net`

**関数の書式**

```text
net.udp_close(socket: net.UdpSocket) -> void
```

**引数**

- `socket` — 閉じる UDP ソケット。

**戻り値**　戻り値はない。

**機能説明**　全別名で閉じた状態を共有する。再度閉じても正常終了する。最後の参照がなくなった場合も自動で閉じる。

**サンプルコード**

```basic
import net

func main()
    let socket = net.udp_bind("127.0.0.1", 0)
    net.udp_close(socket)
    try
        net.udp_local_port(socket)
    catch err: NetworkError
        print("closed")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
closed
```

## `gc`

`import gc` で、循環参照の自動回収と同じ作業を手動で進められる。

### `gc.collect`

**関数名**　`collect`

**モジュール名**　`gc`

**関数の書式**

```text
gc.collect() -> int
```

**引数**

- なし。

**戻り値**　その回に解放を終えた追跡対象の個数。保留作業があっても `0` を返すことがある。

**機能説明**　循環参照の回収を1回分進める。すべての保留作業を終わらせるには `gc.pending()` が false になるまで繰り返す。必要な作業領域を確保できない場合は OverflowError を送出する。

**サンプルコード**

```basic
import gc

struct Node
    links: Node[]
endstruct

func make_cycle()
    let links: Node[] = []
    append(links, Node(links))
endfunc

func main()
    make_cycle()
    while gc.pending()
        gc.collect()
    endwhile
    print(gc.pending(), gc.collect())
endfunc
```

**サンプルコードの実行結果**

```text
false 0
```

### `gc.pending`

**関数名**　`pending`

**モジュール名**　`gc`

**関数の書式**

```text
gc.pending() -> bool
```

**引数**

- なし。

**戻り値**　回収候補や処理途中の作業が残っていれば true、なければ false。

**機能説明**　回収の保留状態を確認する。ヒープの走査や解放は行わない。true でも解放できる対象があるとは限らない。

**サンプルコード**

```basic
import gc

struct Node
    links: Node[]
endstruct

func make_cycle()
    let links: Node[] = []
    append(links, Node(links))
endfunc

func main()
    make_cycle()
    print(gc.pending())
    while gc.pending()
        gc.collect()
    endwhile
    print(gc.pending())
endfunc
```

**サンプルコードの実行結果**

```text
true
false
```

## `test`

実引数は左から右へ一度ずつ評価される。検証に成功した場合、検証関数自身による出力はない。未捕捉の `AssertionError` は標準エラーに診断を出し、終了コードは `1`。

### `test.assert`

**関数名**　`assert`

**モジュール名**　`test`

**関数の書式**

```text
test.assert(condition: bool, fail_msg: str? = null) -> void
```

**引数**

- `condition` — 検証する真偽値。
- `fail_msg` — 失敗メッセージ。省略または null なら「アサーションに失敗しました」。空文字列も指定できる。

**戻り値**　戻り値はない。

**機能説明**　条件が true であれば正常終了する。false であれば呼び出し位置を持つ AssertionError を送出する。

**サンプルコード**

```basic
import test

func main()
    test.assert(2 + 3 == 5)
    try
        test.assert(false, "値を確認してください")
    catch err: AssertionError
        print("検証失敗を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
検証失敗を捕捉
```

### `test.assert_equal`

**関数名**　`assert_equal`

**モジュール名**　`test`

**関数の書式**

```text
test.assert_equal(actual, expected, fail_msg: str? = null) -> void
```

**引数**

- `actual` — 実際の値。byte、int、float、bool、str、これらの Optional、または Optional と比較する null。
- `expected` — 期待する値。actual と通常の `==` で比較できる型を使う。
- `fail_msg` — 失敗メッセージ。省略または null なら「値が一致しません」。空文字列では値の詳細だけを記録する。

**戻り値**　戻り値はない。

**機能説明**　等しくなければ AssertionError を送出する。診断に比較前の実際値と期待値を表示する。文字列は引用符とエスケープで表す。混合数値と NaN の比較は通常の `==` に従う。

**サンプルコード**

```basic
import test

func main()
    test.assert_equal(2 + 3, 5.0)
    print("値が一致しました")
endfunc
```

**サンプルコードの実行結果**

```text
値が一致しました
```

### `test.assert_throws`

**関数名**　`assert_throws`

**モジュール名**　`test`

**関数の書式**

```text
test.assert_throws[E](action: func(), fail_msg: str? = null) -> void
```

**引数**

- `E` — 明示する標準例外型。Error を指定するとすべての標準例外型に一致する。
- `action` — 引数と戻り値のない関数値。1回呼び出す。
- `fail_msg` — 失敗メッセージ。省略または null なら「期待した例外が送出されませんでした」。空文字列では照合の詳細だけを記録する。

**戻り値**　戻り値はない。

**機能説明**　action から指定型の例外が伝播すれば正常終了する。例外が伝播しない場合や異なる型の場合は AssertionError を送出し、期待した型と実際の結果を記録する。system.exit() の終了要求は通常どおり伝播する。

**サンプルコード**

```basic
import test

func invalid()
    throw ValueError("範囲外")
endfunc

func main()
    test.assert_throws[ValueError](invalid)
    print("例外を確認しました")
endfunc
```

**サンプルコードの実行結果**

```text
例外を確認しました
```


## `thread`

独立したワーカースレッドと型付きチャネルを扱う。スレッドごとにヒープ・参照カウント・GC・例外状態は独立する。ワーカーから呼べる標準APIの詳細は[スレッド安全性](XBN-THREAD-SAFETY-REFERENCE.md)を参照する。

### `thread.spawn`

**関数の書式**

```text
thread.spawn(function) -> thread.Thread[T]
thread.spawn(function, value) -> thread.Thread[T]
```

引数を0個または1個受け取るトップレベルの名前付き関数を開始する。値と既定引数を開始元で一度だけ評価し、別スレッドにコピーする。チャネル端点と `net.SharedTcpStream` は開始時の引数だけに含められる。

戻り値がある関数では `T` がその型になり、戻り値がない関数では `thread.Thread[void]` となる。開始対象の具体的な関数と引数型はコンパイル時に確定する。使用中の枠が `thread.MAX_THREADS` に達した場合は、待たずに `ResourceLimitError` を送出する。

**サンプルコード**

```basic
import thread

func square(value: int) -> int
    return value * value
endfunc

func main()
    let worker = thread.spawn(square, 7)
    print(worker.join())
    print(worker.state() == thread.State.Completed)
endfunc
```

**実行結果**

```text
49
true
```

### `thread.Thread[T].join`

**メソッドの書式**

```text
handle.join() -> T
handle.join(timeout: float) -> T
```

ワーカーの終了を待ち、結果を一度だけ受領する。`Thread[void]` では戻り値はない。未捕捉のワーカー例外は元の例外型、メッセージ、発生位置、呼び出し履歴を保持して送出する。

タイムアウトした場合はワーカーの実行を続け、結果を未受領のままにする。終了結果または例外を受領した後の再呼び出しは `ValueError`。ハンドルを破棄してもワーカーは停止しない。

### `thread.Thread[T].state`

**メソッドの書式**　`handle.state() -> thread.State`

対象のワーカーの現在の状態を返す。終了を待たず、結果や例外を受領しない。`join()` の前後で終了状態は変わらない。

| 値 | 意味 |
| --- | --- |
| `thread.State.Running` | 起動中、実行中、または待機中 |
| `thread.State.Completed` | 正常終了し、後始末が完了した |
| `thread.State.Failed` | 異常終了し、後始末が完了した |

### `thread.count`

**関数の書式**　`thread.count() -> int`

プロセス全体の現在のワーカー数を返す。mainは含めない。開始処理中に確保した枠も含め、後始末が完了したワーカーの枠は除く。`join` の実施は枠の解放条件ではない。呼び出し直後に数は変わり得る。

### `thread.MAX_THREADS`

**定数の型**　`int`

プロセス全体のワーカー上限を表す読み取り専用定数。値は64で、`spawn()` の判定と同じ定義を使用する。mainはこの数に含まない。

### `thread.channel`

**関数の書式**　`thread.channel[T](capacity: int) -> thread.Channel[T]`

正の容量を持つチャネルを作る。型引数 `T` は転送可能な値の型とする。容量が範囲外の場合は `ValueError`。満杯の送信や空の受信は待機する。チャネル生成値は送受信の権限を一度ずつ取り出すためのものであり、メッセージや別スレッドの引数には渡せない。

### `thread.Channel[T].take_sender`

**メソッドの書式**　`ch.take_sender() -> thread.Sender[T]`

送信権限を一度だけ取り出す。再取得は `ValueError`。チャネル生成値は取り出した権限を保持しなくなる。

### `thread.Channel[T].take_receiver`

**メソッドの書式**　`ch.take_receiver() -> thread.Receiver[T]`

受信権限を一度だけ取り出す。再取得は `ValueError`。未取得の権限はチャネル生成値が解放されるときに自動で解放する。

### `thread.Sender[T].send`

**メソッドの書式**

```text
tx.send(value: T) -> void
tx.send(value: T, timeout: float) -> void
```

値を複製してチャネルに送る。満杯の場合は待機する。受信権限がすべて消失した場合、または閉じた端点では `ValueError`。タイムアウト時は投入せず、送信用の値を解放する。

### `thread.Receiver[T].receive`

**メソッドの書式**

```text
rx.receive() -> T
rx.receive(timeout: float) -> T
```

キューからFIFO順に値を取得する。空の場合は待機する。最後の送信権限が失われた後も、送信済みの値を先に返す。空になったら `EOFError`。閉じた端点では `ValueError`。タイムアウトや受信値の回復可能な復元失敗では、キューの値を消費しない。

### `thread.Sender[T].close` と `thread.Receiver[T].close`

**メソッドの書式**　`tx.close()` / `rx.close()`

自分の端点だけを閉じる。繰り返し呼んでも状態は変わらない。同一スレッド内の端点の別名も閉状態を共有する。別スレッドへ開始時の引数として渡した端点は別の権限を持つため、片側のcloseでは失われない。

最後の権限を失うと、通信相手の待機を自動で解除する。最後の受信権限が失われた場合、キューの残存値を解放する。正常終了・例外終了・参照の解放・GCによる回収も権限の解放に含む。権限が残っている間の待機解除は保証しない。

### タイムアウト

`send`、`receive`、`join` の `timeout` は秒単位の浮動小数点数である。省略時は無期限に待ち、`0.0` は待たずに試行する。負数、NaN、無限大、表現できない時間は `ValueError`。待ち時間が尽きると `TimeoutError` を送出する。コピーや復元にかかる時間は待機時間には含めない。

タイムアウトは待機を終わらせるだけであり、処理中のワーカーや外部I/Oを中断しない。

### チャネルのサンプル

```basic
import thread

func produce(tx: thread.Sender[int])
    tx.send(10)
    tx.send(20)
endfunc

func main()
    let ch = thread.channel[int](2)
    let worker = thread.spawn(produce, ch.take_sender())
    let rx = ch.take_receiver()
    print(rx.receive())
    print(rx.receive())
    worker.join()
endfunc
```

**実行結果**

```text
10
20
```

### 制約

- ワーカーから `spawn`、`system.exit` を呼べない。未知の呼出先や変更可能なモジュール変数も使用できない。
- `thread.spawn()` は実行プログラムに限る。ローカルモジュールでは利用できるが、XBN 製外部ライブラリ（`--emit=lib`）では使えない。
- ファイル・通常のソケット・stream・関数値・Rust管理参照・Threadハンドルを転送できない。共有TCPとチャネル端点を除き、別スレッドのヒープと所有参照を共有しない。
- チャネル端点や `net.SharedTcpStream` を送受信メッセージや戻り値に含められない。Channel生成値は開始引数としても転送できない。
- 共有メモリ、mutex、アトミック操作、デタッチ、強制終了は提供しない。
- 外部資源の競合、一般のデッドロック、外部I/Oの強制中断は扱わない。
