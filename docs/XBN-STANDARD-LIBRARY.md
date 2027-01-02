# XBN 組み込み関数・標準ライブラリ仕様 v0.2（ベータ）

組み込み関数と標準モジュールの動作、入力の制約、例外を定める。実行文の例は関数本体に置く。構文、型、評価順序、例外処理の共通規則は [言語仕様書](XBN-LANGUAGE-SPEC.md) を参照。コンパイラとランタイムの構成は [処理系実装設計書](XBN-DESIGN-0-1.md) を参照。

関数ごとの書式、引数、戻り値、実行例は [組み込み関数・標準ライブラリリファレンス](XBN-LIBRARY-REFERENCE.md) を参照。ワーカーから利用できる API と条件は [スレッドセーフ性リファレンス](XBN-THREAD-SAFETY-REFERENCE.md) を参照。

## 1. 組み込み関数

`print()`、`len()`、`str()` などの組み込み関数はインポートせずに使える。

### 1.1 コンソール

`print(...)` は0個以上の引数を左から順に標準出力へ表示する。引数を半角スペース1つで区切り、末尾に改行を付ける。文字列は引用符なしで表示し、`null` は `null` と表示する。

`print("Hello", 42)` は `Hello 42` と改行を出力する。`print("")` と `print()` は改行だけを出力する。複数のスレッドが出力しても1回分の出力は混ざらない。出力の順序は保証しない。

`input()` および `input("名前: ")` は対話的な1行入力に使う。`read_line()` は、リダイレクトやパイプを含む標準入力を EOF まで読む用途に使い、結果を `str?` として扱う。どちらも main とワーカーで利用できる。プロセス全体で同時に読み取れるスレッドは1本だけ。競合時は待機せず `ResourceLimitError` を送出し、プロンプトや入力に触れない。成功、EOF、例外では読み取り権限を解放する。

| 標準入力の状態 | `input()` | `read_line()` |
| --- | --- | --- |
| `hello` と入力して Enter | `"hello"` | `"hello"` |
| 何も入力せず Enter | `""` | `""` |
| 入力待ちで操作がない | 入力または EOF まで待つ | 入力または EOF まで待つ |
| 他スレッドが読み取り中 | `ResourceLimitError` | `ResourceLimitError` |
| EOF に達し、返せる入力がない | `EOFError` を送出 | `null` を返す |

EOF は、リダイレクト元のファイルを読み切るか、パイプの送信側が閉じて未読データがなくなると発生する。端末から EOF を通知することもできる。たとえば Unix 系の端末では行頭で Ctrl+D、Windows コンソールでは Ctrl+Z に続けて Enter を押す。

`input()` と `read_line()` は、ファイルやパイプからのバイト列を UTF-8 として読む。不正な UTF-8 に対しては `ValueError` を送出する。LF と CRLF を行末として認識し、返す文字列には行末を含めない。入力末尾に行末がなくても、残りのデータがあれば1行として返す。

たとえば入力が `abc` の3バイトだけなら、最初の呼び出しは `"abc"` を返す。次の呼び出しで `input()` は `EOFError` を送出し、`read_line()` は `null` を返す。

```basic
try
    let name = input("名前: ")
    print(f"こんにちは、{name}さん")
catch e: EOFError
    print("入力が終了しました")
endtry
```

```basic
while true
    let line = read_line()
    if line == null then
        break
    endif
    print(line)
endwhile
```

### 1.2 型変換

`int(x)`、`float(x)`、`bool(x)`、`str(x)` で明示的に型を変換する。

`int(float値)` は有限値の端数をゼロ方向に切り捨てる。`NaN` または符号付きの無限大には `ValueError`、有限だが切り捨て後の値が `int` の範囲外になる場合は `OverflowError` を送出する。床・天井・丸めには `math.floor()`、`math.ceil()`、`math.round()` を使う。

`int` から `byte` への変換は `byte(n)` と書き、`n` が `0`〜`255` の範囲外なら `ValueError` を送出する。

`int(str値)` と `float(str値)` は前後の ASCII 空白を取り除き、残りの文字列全体を数値として読む。`int()` は符号付き十進整数を受け付ける。`float()` は符号付き十進数を受け付け、整数表記、小数点、指数を使える。書式が不正な文字列には `ValueError` を送出する。整数が `int` の範囲外の場合や、`float` の変換結果が有限でない場合も同じ例外を送出する。

| 式 | 結果 |
| --- | --- |
| `int("  -42 ")` | `-42` |
| `int("0xFF")` | `ValueError` |
| `int("12abc")` | `ValueError` |
| `float("3")` | `3.0` |
| `float("1.25e-3")` | `0.00125` |
| `float("NaN")` | `ValueError` |
| `float("1e400")` | `ValueError` |

`bool(x)` は次の規則に従う。空配列を直接渡すときも要素型の指定が必要。

| 入力 | `false` になる値 | `true` になる値 |
| --- | --- | --- |
| `bool` | `false` | `true` |
| `int` | `0` | ゼロ以外 |
| `float` | `0.0`、`-0.0` | ゼロ以外。NaN も `true` |
| `str` | `""` | 空文字列以外。`"false"` も `true` |
| 配列 | 要素数が0 | 要素数が1以上 |

### 1.3 書式

`format("...{:書式}...", value)` は [言語仕様書](XBN-LANGUAGE-SPEC.md) の第4.1節で定義する f 文字列と同じ書式指定を使う。書式文字列はリテラルや `const` などのコンパイル時定数に限る。書式と値の型が適合しなければコンパイルエラーとする。

```basic
let pi = 3.14159
print(format("円周率: {:.2f}", pi))  ' 円周率: 3.14
```

### 1.4 配列

一次元配列には `append(a, value)`、`remove_at(a, i)`、`len(a)` を使う。

- `sort(a)` は `byte`、`int`、`float`、`str` の要素を昇順に並べ替える。文字列は Unicode コードポイント順とする。要素に NaN があれば配列を変更せずに `ValueError` を送出する。
- `reverse(a)` は要素の並びを逆順にする。要素の型は問わない。
- `contains(a, value)` は等しい要素があれば `true`、なければ `false` を返す。[言語仕様の等価比較](XBN-LANGUAGE-SPEC.md#31-演算と代入)と同じ規則を使う。比較できない要素型はコンパイルエラーになる。

3つの関数は一次元配列を対象とする。`sort` と `reverse` に戻り値はない。元の配列を変更するため、同じ配列を参照している変数からも結果が見える。元の順序を残すには、先に `copy(a)` で配列を複製する。

`array(初期値, 次元1, 次元2, ...)` で矩形配列を生成する。第1引数は全要素の初期値。残りの引数で各次元の長さを順に指定する。初期値の式は次元の長さの式より先に一度だけ評価する。

```basic
let matrix = array(0, 3, 4)    ' 3×4 の int[,] を 0 で初期化
let cube = array(0, 3, 4, 5)  ' 3×4×5 の int[,,] を 0 で初期化
```

各次元の長さは `int`。`0` は有効な長さで、負の長さには `ValueError` を送出する。総要素数が `int` の範囲を超える場合は `OverflowError` を送出する。初期値が参照型なら、すべての要素が同じ参照先を共有する。

`len(matrix)` は総要素数を返す。`len(matrix, dimension)` は指定した次元の長さを返す。次元番号は `0` 始まり。範囲外なら `IndexError` を送出する。

たとえば `array(0, 3, 4)` で作った配列では、`len(matrix)` は `12`、`len(matrix, 0)` は `3`、`len(matrix, 1)` は `4`。

### 1.5 バイト列

`len(data)` はバイト数を返す。`append(data, value)` は `byte` と `int` を受け付ける。`int` が `0`〜`255` の範囲外と静的に分かる場合はコンパイルエラーとし、実行時に判明した場合は `ValueError` を送出する。

`slice(data, start, count)` は指定範囲のバイト列を返す。

`encode(text)` / `decode(data)` の文字コードは UTF-8 固定。`decode()` に不正な UTF-8 を渡すと例外を送出する。

### 1.6 辞書と集合

辞書には `len(d)`、`contains(d, key)`、`remove(d, key)`、`keys(d)`、`values(d)`、`get(d, key)` を使う。`keys(d)` と `values(d)` は同じ挿入順に従い、同じ位置のキーと値が対応する。

`dict[K, V]` の `get(d, key)` は、`V` が Optional 型なら `V`、それ以外なら `V?` を返す。たとえば `dict[str, int?]` では、キーが存在しない場合も格納値が `null` の場合も `int?` の `null` が返る。キーの有無は `contains(d, key)` で確認する。

集合には `add(s, value)`、`len(s)`、`contains(s, value)`、`union(a, b)`、`intersection(a, b)` を使う。

### 1.7 クローズ状態

`is_closed(value)` はクローズ済みなら `true` を返す。引数は次の型を受け付ける。

| 型 | `true` になる条件 |
| --- | --- |
| `stream[T]` | 反復を終え、後始末が済んだ |
| `Closeable` を実装した構造体 | 公開メソッド `is_closed()` が `true` を返した |
| `files.File` | `files.close()` や `with` で閉じた |
| `net.TcpStream` | 接続全体が閉じた |
| `net.TcpListener` | `net.tcp_close()` や `with` で閉じた |
| `net.UdpSocket` | `net.udp_close()` や `with` で閉じた |

ストリームの作成直後、値を生成している間、`yield` で一時停止している間は `false` を返す。最後の値を受け取った直後も、反復を終えるまでは `false` を返す。後始末から例外が伝播した場合も、その反復は終了し、`true` を返す。

標準のファイル・ソケットでは `handle.close()` も既存のクローズ関数を呼ぶ。`handle.is_closed()` は `is_closed(handle)` と同じ状態を返す。

ファイルを末尾まで読んだ場合も、ハンドルが開いていれば `false` を返す。TCP は1バイト以上の読み取りでEOFを検出すると閉じる。同じ値を共有する変数からは同じ状態が見える。

引数の式は通常どおり評価する。状態を調べる際は読み込みやクローズを行わず、ストリームの本体を開始・再開しない。

### 1.8 浅いコピー

`copy(value)` は、配列、辞書、集合、バイト列から、同じ型の新しいコンテナを作る。引数は一度だけ評価する。配列は階数と各次元の長さ、辞書は挿入順を保つ。コピー後の要素の置換や追加・削除は、元のコンテナに影響しない。

浅いコピーでは、各要素に通常の代入と同じコピー規則を適用する。参照型の要素は参照先を共有する。入れ子の配列では外側だけをコピーする。構造体の要素はフィールドをコピーし、参照型フィールドの参照先を共有する。

直接の引数は上記のコンテナに限る。構造体、列挙型、`bytes` 以外の基本型、関数値、ファイル・ソケット・ストリームのハンドルは受け付けない。対象外の型や引数の個数の誤りはコンパイルエラーとする。Optional のコンテナは、非 `null` に絞り込むか `??` で値を取り出してから渡す。参照先まで再帰的にコピーする機能は提供しない。

```basic
let original = [[1, 2], [3, 4]]
let copied = copy(original)
copied[0][0] = 9
print(original[0][0])  ' 9: 内側の配列は共有する
copied[1] = [5, 6]
print(original[1][0])  ' 3: 外側の配列は独立している
```

### 1.9 ブロックの終了処理

`ContextManager[T]` の `enter() -> T` はブロックで使う値を返す。`exit()` は管理対象の終了処理を行う。

標準のファイル・ソケットは自分の型を `T` としてこの契約を実装する。対象は `files.File`、`net.TcpStream`、`net.TcpListener`、`net.UdpSocket`。`enter()` は同じハンドルを返し、`exit()` はそれを閉じる。別名を持っていても閉じた状態は共通となる。利用者が定義する管理対象と各終了経路は[言語仕様の第6.3節](XBN-LANGUAGE-SPEC.md#63-with-によるクローズ)を参照。

## 2. 標準モジュール

標準モジュールは `import files` のように読み込む。関数は `files.read_text()` のようにモジュール名を付けて呼び出す。

| モジュール | 主な機能 |
| --- | --- |
| `math` | 数学関数、三角関数 |
| `datetime` | 日付、時刻、時間差 |
| `random` | 乱数生成 |
| `files` | ファイル・ディレクトリ操作 |
| `path` | パス操作 |
| `env` | 環境変数、コマンドライン引数 |
| `json` | JSON の読み書き |
| `base64` | バイト列と Base64 文字列の変換 |
| `url` | HTTP・HTTPS の URL の解析、構成要素の符号化と復号 |
| `regex` | 正規表現 |
| `string` | 文字数、バイト数、部分文字列 |
| `system` | OS 情報、終了コード、時間計測 |
| `http` | HTTP / HTTPS クライアント |
| `net` | TCP・UDP 通信 |
| `test` | 条件、値、例外の検証 |
| `gc`（v0.2） | 循環参照の分割回収 |

### 2.1 `files` — ファイルとディレクトリ

`files` はテキストとバイナリの一括読み書き、バイナリストリーム、ディレクトリ操作を扱う。ファイルは明示的に閉じられ、自動クローズにも対応する。

| 用途 | 関数 |
| --- | --- |
| テキストを一括で読む | `files.read_text(path)` |
| テキストを一括で書く | `files.write_text(path, text)` |
| バイナリを一括で読む | `files.read_bytes(path)` |
| バイナリを一括で書く | `files.write_bytes(path, data)` |
| テキストを1行ずつ反復する | `files.lines(path)` |
| 開いたファイルからテキストを1行読む | `files.read_line(handle)` |
| ファイルを開く | `files.open(path, mode)` |
| ファイルを閉じる | `files.close(handle)` |
| 開いたファイルから `bytes` を読む | `files.read(handle, count)` |
| 開いたファイルに `bytes` を書く | `files.write(handle, data)` |

`files.open(path, mode)` は次のオープンモードを受け付ける。

| モード | 動作 |
| --- | --- |
| `"rb"` | 既存のファイルをバイナリ読み取り用に開く |
| `"wb"` | バイナリ書き込み用に開く。既存の内容は消去し、ファイルがなければ作成する |
| `"ab"` | バイナリ追記用に開く。ファイルがなければ作成する |

`files.open()` は `files.File` 型のハンドルを返す。代入で同じハンドルを共有し、ファイル位置も共有する。

`files.close(handle)` を呼ぶと、そのハンドルを共有するすべての変数から見て閉じた状態になる。閉じたハンドルの読み書きは `FileError` を送出する。閉じたハンドルへの `close()` は何もせず正常に終わる。`close()` は `finally` からも呼べる。

明示的に閉じなければ、最後の参照がなくなった時点で自動的に閉じる。

`files.read(handle, count)` は最大 `count` バイトを返す。残りが `count` より少なければ残りのバイトだけを返し、EOF なら空の `bytes` を返す。`count` が `0` ならファイル位置を変えず、空の `bytes` を返す。負の `count` には `ValueError` を送出する。

`files.write(handle, data)` は `data` の全バイトを書き込んで正常終了する。書き込みに失敗すると `FileError` を送出し、それまでに書いたデータは残ることがある。

モードに合わない操作や OS による読み書きの失敗も `FileError` になる。

`files.read_text(path)` はファイルを UTF-8 として読み、LF・CRLF や末尾の改行をそのまま返す。先頭の UTF-8 BOM は、文字列の先頭の `U+FEFF` として保持する。不正な UTF-8 には `ValueError` を送出する。

`files.write_text(path, text)` は `text` を UTF-8 で書き込む。改行の変換や BOM の自動追加は行わない。ファイルがない、権限がないなど、OS によるテキストファイルの読み書きの失敗は `FileError` とする。

#### 行単位の読み取り

`files.read_line(handle) -> str?` は現在位置から UTF-8 の1行を読む。`files.read()` と同じ位置を使い、行末の LF または CRLF を取り除く。単独の CR は取り除かない。空行は空文字列、EOF は `null`。最終行に改行がなくてもその行を返す。不正な UTF-8 は `ValueError`、閉じたハンドルや書き込み用ハンドルの読み取りは `FileError` とする。

`files.lines(path) -> stream[str]` は最初の反復でファイルを開く。行の区切りと UTF-8 の扱いは `read_line` と同じ。ファイル全体は保存せず、次に返す1行と先読みバッファだけを保持する。EOF、`break`、`return`、例外のいずれで反復を終えてもファイルを閉じる。

#### ファイル操作

| 関数 | 動作 |
| --- | --- |
| `files.size(path) -> int` | 通常ファイルのバイト数を返す |
| `files.copy(source, destination)` | 通常ファイルの内容を新しい宛先に複製する |
| `files.rename(source, destination)` | 同じファイルシステム内でファイルを移動・改名する |
| `files.remove(path)` | ファイルまたはシンボリックリンクを削除する |

`size` と `copy` はリンクの参照先を使う。`rename` と `remove` はリンク自体を操作し、ディレクトリは対象にしない。`copy` と `rename` は既存の宛先を上書きしない。同じファイルを指定したときや、宛先がリンク切れのときも `FileError` とする。書き込みに失敗しても、途中まで書いたコピー先は削除しない。

#### ディレクトリ操作

| 関数 | 動作 |
| --- | --- |
| `files.exists(path) -> bool` | 指定したパスが存在するかを返す |
| `files.is_dir(path) -> bool` | 指定したパスがディレクトリかを返す |
| `files.list_dir(path) -> str[]` | 直下の項目名を返す。`.` と `..` を除き、Unicode コードポイント順に並べる |
| `files.create_dir(path)` | 指定したディレクトリを1つ作成する |

`files.exists()` と `files.is_dir()` は、パスが存在しなければ `false` を返す。シンボリックリンクの場合は参照先を調べるため、リンク切れも `false` を返す。権限不足などで確認できない場合は `FileError` を送出する。

`files.list_dir()` は、パスが存在しない場合やディレクトリでない場合に `FileError` を送出する。`files.create_dir()` は、親ディレクトリが存在しない場合や同名の項目が存在する場合に `FileError` を送出する。

### 2.2 `path` — パス操作

`import path` で次の関数を利用できる。ファイルの存在にかかわらず、実行中の OS のパス規則に従って文字列を扱う。

| 関数 | 動作 |
| --- | --- |
| `path.join(base, part)` | パスを結合する |
| `path.basename(value)` | 最後の要素を返す |
| `path.dirname(value)` | 親ディレクトリ部分を返す |
| `path.extension(value) -> str?` | ドットを除いた拡張子を返す。なければ `null` |
| `path.is_absolute(value) -> bool` | 絶対パスかどうかを返す |

たとえば `path.extension("report.txt")` は `"txt"` を返す。

`path.join(base, part)` は `part` が絶対パスなら `part` を返す。相対パスを結合するときは `..` をそのまま保つ。

`path.dirname("report.txt")` は `"."` を返す。ルートパスの親はルート自身とする。

`path.extension(".gitignore")` と `path.extension("report.")` は `null` を返す。`path.extension("archive.tar.gz")` は `"gz"` を返す。

### 2.3 `datetime` — 日時

日時を表す型は `Date`、`Time`、`DateTime`、`Duration`。`Date`、`Time`、`DateTime` は不変の値型。現在の時点は `datetime.now()` で取得する。`DateTime` は時点を UTC で保持し、タイムゾーンを保持しない。

生成・表示・日付の取り出しには列挙型 `datetime.Zone` を使う。末尾の引数を省略すると `datetime.Zone.Local`（OS のローカル時刻）になる。UTC には `datetime.Zone.Utc` を指定する。

| 操作 | 使用例 |
| --- | --- |
| 年月日と時分秒を UTC として解釈 | `datetime.datetime(2026, 1, 1, 2, 30, 0, datetime.Zone.Utc)` |
| 同じ時点を UTC で表示 | `datetime.format(stamp, "%Y-%m-%d %H:%M", datetime.Zone.Utc)` |
| 現在のローカル日付を取得 | `datetime.date(datetime.now())` |
| 時点から UTC の日付を取得 | `datetime.date(stamp, datetime.Zone.Utc)` |
| 年月日から日付を生成 | `datetime.date(2000, 9, 22)` |

日付はグレゴリオ暦の年 `1`〜`9999`。時は `0`〜`23`、分と秒は `0`〜`59`。存在しない日付や範囲外の値には `ValueError` を送出する。日付は `year`、`month`、`day` を持つ。ローカル時刻から時点を作る際、夏時間の切り替えなどで時刻が欠けるか重複した場合も `ValueError` を送出する。

`Duration` は秒とナノ秒の精度を基本とし、日時への加減算や日時同士の差に使う。たとえば `datetime.days(1)`、`datetime.hours(3)`、`datetime.total_seconds(elapsed)` が使える。`total_seconds()` などはモジュールの通常関数として呼び出す。

`datetime.days(1)` は固定の86,400秒を表す。`DateTime` に加えると時点が24時間進む。途中で OS ローカルの UTC オフセットが変わると、翌日の同じ現地時刻になるとは限らない。

#### RFC 3339 の読み書き

`datetime.parse_rfc3339(text: str) -> DateTime` は、末尾に `Z` または `±HH:MM` が付いた日時を読む。日付と時刻の区切りは `T` とし、小文字の `t` と `z` も受け付ける。元のオフセットは保持しない。

`datetime.format_rfc3339(value: DateTime) -> str` は、常に UTC の `+00:00` 付きで書き出す。たとえば `2026-12-20T09:00:00+09:00` を読み書きすると `2026-12-20T00:00:00+00:00` になる。どちらの関数も OS のタイムゾーンを使わない。

小数秒は省略するか、小数点の後に1〜9桁を指定する。出力はナノ秒まで正確に表し、小数部がゼロなら省略する。うるう秒（秒が `60`）、10桁以上の小数秒、不正な日時やオフセット、オフセットの省略には `ValueError` を送出する。入力の年と UTC 変換後の年はともに `1`〜`9999` に限る。

#### 日時の書式

`datetime.format()` の書式指定子は時刻の基準によらない。書式文字列は実行時に渡せる。未知の指定子や、末尾に単独で現れる `%` には `ValueError` を送出する。

| 指定子 | 意味 |
| --- | --- |
| `%Y` | 4桁の年 |
| `%m` | 2桁の月 |
| `%d` | 2桁の日 |
| `%H` | 2桁の時 |
| `%M` | 2桁の分 |
| `%S` | 2桁の秒 |
| `%%` | `%` そのもの |

たとえば書式 `"%Y-%m-%d %H:%M:%S"` では、`2026-12-01 10:30:00` のような文字列を返す。

### 2.4 `math` — 数学

丸め関数は `import math` で利用できる。引数と戻り値の型はいずれも `float` とする。

| 関数 | 動作 | 例 |
| --- | --- | --- |
| `math.floor(x)` | 負の無限大の方向へ丸める | `math.floor(-2.3)` は `-3.0` |
| `math.ceil(x)` | 正の無限大の方向へ丸める | `math.ceil(-2.3)` は `-2.0` |
| `math.round(x)` | 最も近い整数値へ丸める。ちょうど中間ならゼロから遠い方を選ぶ | `math.round(2.5)` は `3.0`、`math.round(-2.5)` は `-3.0` |

`NaN` と符号付きの無限大はそのまま返す。整数型が必要な場合は `int(math.round(x))` のように明示変換する。

| 関数・定数 | 動作 |
| --- | --- |
| `math.abs(x)` | 絶対値を引数と同じ型で返す。`int` の最小値には `OverflowError` を送出する |
| `math.sqrt(x)` | 平方根を `float` で返す。負の値には `NaN` を返す |
| `math.sin(x)` | 正弦を `float` で返す |
| `math.cos(x)` | 余弦を `float` で返す |
| `math.tan(x)` | 正接を `float` で返す |
| `math.log(x)` | 自然対数を返す |
| `math.log10(x)` | 10 を底とする対数を返す |
| `math.exp(x)` | 自然対数の底 e の `x` 乗を返す |
| `math.pow(x, y)` | `x` の `y` 乗を浮動小数点で計算する |
| `math.atan2(y, x)` | 正の x 軸から点 (x, y) への角度をラジアンで返す |
| `math.min(a, b)` | 2値の小さい方を返す |
| `math.max(a, b)` | 2値の大きい方を返す |
| `math.clamp(x, min, max)` | 値を上下限に収める |
| `math.PI` | 円周率を `float` 定数として提供する |
| `math.E` | 自然対数の底を `float` 定数として提供する |

三角関数の角度はラジアンで指定する。

`log`、`log10`、`exp`、`pow`、`atan2` の戻り値は `float` とする。対数は負の数に `NaN`、ゼロに負の無限大を返す。`pow` は有限な負の底と有限の非整数の指数に `NaN` を返す。ゼロ乗は底が `NaN` でも `1.0` になる。`exp` と `pow` の浮動小数点のオーバーフローは例外ではなく無限大になる。

`min`、`max`、`clamp` は `int` 引数だけなら整数のまま計算する。引数がすべて `byte` の場合は候補が同順位になるため、少なくとも1つを `int` か `float` に明示変換する。`float` 引数があれば、整数を `float` に変換して `float` を返す。無限大も比較できる。`min` と `max` は引数に `NaN` があれば `NaN` を返す。`-0.0` と `+0.0` では、小さい方を `-0.0`、大きい方を `+0.0` とする。

`clamp` は下限が上限を超える場合、値が `NaN` でも `ValueError` を送出する。それ以外では、値か上下限が `NaN` なら `NaN` を返す。範囲内の値はそのまま返す。`-0.0` と `+0.0` は同じ境界値とみなし、範囲内なら元の値の符号を保つ。

### 2.5 `random` — 乱数

乱数生成の関数は `import random` で利用できる。

| 関数 | 結果 |
| --- | --- |
| `random.int(min, max)` | `min` と `max` を両端に含む範囲から一様に `int` を選ぶ。`min > max` なら `ValueError` |
| `random.float()` | `0.0` 以上 `1.0` 未満の `float` を生成する |

`random.seed(n)` は `int` のシードで呼び出したスレッドの乱数列を初期化し直す。乱数状態はスレッドごとに独立する。同じ `xbn` バージョンでは、同じシードを指定して同じ乱数関数を同じ引数・順序で呼ぶと、OS が異なっても結果が一致する。シードを指定しない場合は自動で初期化する。

暗号学的乱数は将来追加する。

### 2.6 `regex` — 正規表現

正規表現の関数は `import regex` で利用できる。

| 関数 | 動作 |
| --- | --- |
| `regex.compile(pattern: str) -> regex.Regex` | パターンをコンパイルし、繰り返し使える正規表現を返す |
| `regex.is_match(pattern, text) -> bool` | 文字列のどこかに一致があれば `true` を返す |
| `regex.find(pattern, text) -> str?` | 最初に一致した部分を返す。一致がなければ `null`、長さゼロの一致は `""` を返す |
| `regex.find_all(pattern, text) -> str[]` | 重ならない一致を出現順に返す |
| `regex.replace(pattern, text, replacement) -> str` | すべての一致を指定した文字列に置き換える |
| `regex.split(pattern, text) -> str[]` | 一致部分を区切りにして分割する |

`compile` 以外の第1引数には、文字列か `regex.Regex` を渡す。同じパターンで複数の文字列を調べるときは、`compile` の戻り値を使い回せる。最後の参照がなくなると、コンパイル結果を解放する。

不正なパターンを渡すと、パターンを受け取った関数の呼び出し位置で `ValueError` が発生する。

正規表現の基本構文は次のとおり。大文字と小文字を区別する。後方参照、先読み、後読みは対象外。

| パターン | 意味 |
| --- | --- |
| `.` | LF を除く1 Unicode コードポイント |
| `[abc]` | 文字の集合 |
| `[a-z]` | 文字の範囲 |
| `[^abc]` | 文字集合の否定 |
| `^` | 入力全体の先頭 |
| `$` | 入力全体の末尾 |
| `()` | グループ化 |
| `\|` | 選択 |
| `*`、`+`、`?`、`{n}`、`{n,m}` | 繰り返し |

たとえば `regex.find("[0-9]+", "id=42")` は `"42"` を返す。

一致は入力の先頭に近い位置から探す。同じ位置では `|` の左側から試す。繰り返しは後続のパターンが成立する範囲で、できるだけ長く一致する。`regex.find("a|ab", "ab")` は `"a"`、`regex.find("a+", "aaa")` は `"aaa"` を返す。

複数の一致を扱う3関数は同じ規則で検索する。長さゼロの一致を返した後は、次の Unicode コードポイントから探す。入力の末尾なら検索を終える。長さのある一致の終端と同じ位置では、長さゼロの一致を重ねて返さない。たとえば `find_all("a*", "ab")` は `["a", ""]` を返す。空文字列の一致は入力の末尾にある。

一致がなければ、`find_all` は空配列、`replace` は元の文字列、`split` は元の文字列を1要素とする配列を返す。置換文字列はそのまま使い、`$1` などを展開しない。分割では先頭・末尾や連続した区切りによる空要素を残す。

正規表現の特殊文字をそのまま検索する場合は、正規表現内で直前にバックスラッシュを付ける。たとえば `regex.find("""\.""", "a.b")` は `"."` を返す。

### 2.7 `json` — JSON

形が決まった JSON は `json.decode[T](text)` で型 `T` の値として読み、`json.encode(value)` で文字列に戻せる。形が不定の JSON や未知のキーを残したい場合は、`json.parse()` と `json.stringify()` で `json.Json` を扱う。

```basic
import json

struct User
    name: str
    age: int
    nickname: str?
endstruct

func main()
    let user = json.decode[User]("""{"name":"Aya","age":25,"role":"editor"}""")
    user.age += 1
    print(json.encode(user))
endfunc
```

出力は `{"age":26,"name":"Aya","nickname":null}`。構造体のフィールド名が JSON キーになる。定義にない `role` は読み飛ばし、欠落した Optional の `nickname` は `null` として書き出す。

- 対応型は `bool`、`int`、`float`、`str`、一次元配列、構造体、Optional。配列や構造体の要素にもこれらの型を使える。未対応の型はコンパイルエラーになる。
- 非公開フィールドを持つ構造体は読み書きできない。配列、Optional、別の構造体の内部にある場合もコンパイルエラーになる。
- コンストラクターを持つ構造体は `json.decode` で生成できない。入れ子も対象とする。公開フィールドだけの型は `json.encode` で書き出せる。
- 必須フィールドの欠落、必須値への `null`、型の不一致では `ValueError` を送出する。メッセージは `$.users[2].age` のように位置を示す。
- Optional はキーの欠落と明示的な `null` を区別しない。数値の読み方と重複キーの扱いは `json.parse()` と同じ。変換先が `int` なら整数だけを受け付け、`float` なら整数と浮動小数点数を受け付ける。

JSON の数値は、小数点と指数のどちらもなければ `int` として保持する。どちらかを含む数値は `float` として保持する。`int` の範囲外の整数や、変換結果が有限の `float` にならない数値には `ValueError` を送出する。

| JSON の数値 | 結果 |
| --- | --- |
| `9007199254740993` | `int` として正確に保持 |
| `3.0` | `float` として保持 |
| `3e0` | `float` として保持 |
| `9223372036854775808` | `ValueError` |
| `1e400` | `ValueError` |

`json.as_int(value)` は `int` として保持された数値だけを受け付ける。`json.as_float(value)` は両方を受け付け、`int` なら通常の規則で `float` に変換する。

| 状況 | 例外 |
| --- | --- |
| `json.parse()` への入力の構文が不正 | `ValueError` |
| `json.parse()` への入力に、同じオブジェクト内で重複するキーがある | `ValueError` |
| JSON オブジェクトで存在しないキーを添字で参照する | `KeyError` |
| JSON 配列で範囲外の添字を使う | `IndexError` |
| 配列に文字列キーを使う、数値を `json.as_string()` に渡すなど、値の種類が操作に合わない | `ValueError` |
| `json.number()` に `NaN` または無限大を渡す | `ValueError` |

```basic
import json
let data: json.Json = json.parse("""{"name": "Alice", "age": 25}""")
let name: str = json.as_string(data["name"])
let age: int = json.as_int(data["age"])
let output = json.object()
json.set(output, "name", json.string(name))
json.set(output, "age", json.number(age))
print(json.stringify(output))
```

### 2.8 `system` — OS とプロセス

`system.os()` は実行中の OS を `"linux"`、`"windows"`、`"macos"` のいずれかの `str` で返す。

`system.monotonic_ns()` はプログラム起動からの経過時間をナノ秒単位の `int` で返す。すべてのスレッドで同じ起動時刻を基準とする。OS の時計を変更しても値は逆戻りしない。2回の呼び出しの差で経過時間を計測できる。

`system.sleep(seconds: float) -> void` は、呼び出したスレッドだけを指定した秒数以上休止する。小数秒も指定できる。0 秒なら待たずに戻る。再開時刻は OS の負荷とタイマーの精度に左右される。負数、NaN、無限大、2 の 64 乗以上の秒数には `ValueError` を送出する。

`system.exit(code: int, now: bool = false)` は主スレッドからプログラムを終了する。ワーカーからは呼び出せない。`code` は `0`〜`255` を指定する。範囲外なら `now` の値にかかわらず `ValueError` を送出する。

`system.exit(12)` は終了要求を伝える。呼び出し元を含め、実行中の `finally` と `with` の後始末を内側から順に実行する。`catch` は終了要求を捕捉しない。`finally` から例外が伝播すると、終了要求を取り消す。ワーカーがいる場合は [言語仕様の終了規則](XBN-LANGUAGE-SPEC.md#例外と終了) に従う。

`system.exit(12, now=true)` は後始末を実行せず、終了コード `12` で直ちにプロセスを終了する。メモリの解放とファイル・ソケットの回収は OS に任せる。OS に渡した出力は取り消さないが、未送信のバッファやディスクへの書き込み完了は保証しない。

`system.run(program, args)` は実行ファイル名と文字列の引数配列を別々に受け取る。シェルを経由せず子プロセスを起動し、同期実行する。第3引数に `bytes` を渡すと、そのバイト列を子プロセスの標準入力に送る。省略した場合は、子プロセスの標準入力にすぐ EOF を通知する。子プロセスは呼び出したスレッドの環境設定を引き継ぐ。

結果は `exit_code: int?`、`stdout: bytes`、`stderr: bytes` を持つ。終了コードが `0` 以外でも結果を返す。終了コードを取得できなければ `exit_code` は `null`。実行ファイルが見つからない場合、OS が起動を拒否した場合、子プロセスとの入出力に失敗した場合などは `ProcessError` を送出する。

### 2.9 `env` — 環境変数とコマンドライン引数

`env.get(name)` は環境変数の値を `str?` で返す。未設定なら `null`、空の値が設定されていれば `""` を返す。`env.set(name, value)` は自スレッドの環境変数の設定を変更し、`env.unset(name)` は削除する。未設定の名前を削除しても正常に終了する。ワーカーは開始時に親の環境設定を複製し、その後の変更は独立する。

`env.args()` は、実行ファイル名を除いたコマンドライン引数を渡された順に `str[]` で返す。引数がなければ空の配列を返す。呼び出すたびに新しい配列を返し、返された配列の変更は後続の呼び出しに影響しない。

### 2.10 `http` — HTTP クライアント

`http` は HTTP/HTTPS クライアントを提供する。メソッドは `get()`、`post()`、`put()`、`patch()`、`delete()`。

`get()` と `delete()` は URL の後に `options` を渡せる。`post()`、`put()`、`patch()` の引数は URL、本文、省略可能な `options` の順。本文には `str` または `bytes` を渡す。`str` は UTF-8 に変換し、`bytes` はそのまま送信する。`options` を省略すると既定の設定を使う。リクエストのヘッダー名と値は `options.headers` に文字列で指定する。

`http.request_options()` はタイムアウトが30.0秒で、ヘッダーが空の設定を返す。引数を渡す場合は `timeout: float`（秒）、`headers: dict[str, str]` の順に指定する。引数名を書いても順番は変わらず、ヘッダーだけは指定できない。ヘッダーを省くと呼び出しごとに新しい空の辞書を作る。

作成後は `options.timeout` と `options.headers` に再代入できない。ヘッダー辞書の要素は更新できる。渡した辞書と `options.headers` は同じ辞書を指し、どちらからの変更も次のリクエストに反映する。

タイムアウトはリクエスト全体に適用する。接続開始から本文をすべて受信するまでを計測し、リダイレクトも含める。`0` 以下や非有限の設定値には `ValueError`、時間切れには `NetworkError` を送出する。

`GET` では、応答が `301`、`302`、`303`、`307`、`308` のいずれかで `Location` があれば、最大10回、自動で追跡する。`POST`、`PUT`、`PATCH`、`DELETE` はリダイレクト応答をそのまま返す。11回目の追跡が必要な場合や、追跡先が HTTPS から HTTP に切り替わる場合は `NetworkError` を送出する。

追跡前後で URL のスキーム・ホスト・ポートがすべて一致する場合に限り、`options.headers` を引き継ぐ。どれかが変われば、指定されたヘッダーをすべて外す。後続のリダイレクトで元の接続先に戻っても、外したヘッダーは復元しない。

HTTPS では TLS 証明書を検証する。初期版では検証を無効化する設定を提供しない。

応答は `status: int`、`headers: dict[str, str[]]`、`body_bytes: bytes` を持つ。404 や 500 も HTTP 応答として返し、通信失敗やタイムアウトでは例外を送出する。

`headers` のキーは小文字のヘッダー名。同名のヘッダーの値は受信順の配列にまとめる。たとえば `headers["set-cookie"]` で個々の値を取得できる。

`body_bytes` は受信した本文を変換せずに保持する。テキストとして読むには `decode(response.body_bytes)` を使う。空の本文は空文字列になり、不正な UTF-8 では `decode` が `ValueError` を送出する。

```basic
let options = http.request_options(timeout=10.0, headers={"Content-Type": "application/json"})

let response = http.post(url, json.stringify(data), options)
```

### 2.11 `net` — TCP と UDP

`net` は TCP・UDP 通信を提供する。この節の関数は `import net` で利用する。接続や通信に失敗すると `NetworkError` を送出する。

#### TCP 接続と読み書き

| 関数 | 動作 |
| --- | --- |
| `net.tcp_connect(host, port) -> net.TcpStream` | 指定したホストとポートに同期接続する |
| `net.tcp_read(stream, count) -> bytes` | 最大 `count` バイトを返す。相手が送信を終え、残りのデータもなければ空の `bytes` を返す |
| `net.tcp_write(stream, data)` | `bytes` の全データを書き込む |
| `net.tcp_close(stream)` | 接続を閉じる |

#### 共有 TCP 接続

接続・受け付けで生成した `net.TcpStream` は、変換せずにワーカーの開始引数として渡せる。すべての共有先は同じ接続と閉状態を参照する。

読み取りと書き込みを1件ずつ同時に行える。同方向の操作がすでに実行中なら、後から呼び出した操作は待つことなく `ResourceLimitError` を送出する。引数の誤りや同方向の競合だけでは接続を閉じない。

いずれかの共有先で接続を閉じると、接続全体を閉じ、待機中の読み書きを解除する。クローズによって通信を続けられなくなった操作は `NetworkError` を送出する。再クローズは正常に終了する。1バイト以上の読み取りで相手のEOFを検出した場合は空のバイト列を返し、接続を閉じる。0バイトの読み取りは通信せず、EOFとは扱わない。通信エラーでも接続を閉じる。送信の途中でエラーになった場合、すでに相手へ送ったバイトは取り消さない。

ワーカーの正常終了や別名の解放だけでは、ほかの共有先が残っている接続を閉じない。最後の共有参照を解放すると接続を閉じる。ワーカーが未捕捉例外などで異常終了した場合は、開始引数に含まれる共有接続を閉じて、ほかの共有先の通信待機も解除する。ワーカーを開始できなかった場合は元の接続を維持する。

`net.TcpStream` は `Closeable` と `ContextManager[net.TcpStream]` に対応する。`with` を抜けると接続全体を閉じる。

[実行例: 多人数TCPチャット](../examples/tcp-chat.xbn)

**制約**

- ファイルのハンドルは別スレッドへ渡せない。
- `net.TcpStream` はワーカーの戻り値、チャネルのメッセージ、Rust 製外部ライブラリの公開APIには指定できない。入れ子の値も同じ制約に従う。
- 相手のEOFを検出した後に返信することはできない。TCP の半閉鎖は提供しない。
- 利用者向け共有メモリやロック、通信の強制中断APIは提供しない。

#### TCP の待ち受け

| 関数 | 動作 |
| --- | --- |
| `net.tcp_listen(host, port) -> net.TcpListener` | 指定アドレスとポートで待ち受けを開始する |
| `net.tcp_accept(listener) -> net.TcpStream` | 接続が来るまで待ち、接続済みのストリームを返す |
| `net.tcp_accept(listener, timeout)` | 待機時間を指定して接続を受け付ける |
| `net.tcp_close(listener)` | 待ち受けを終了する |
| `net.tcp_local_port(listener) -> int` | 実際に割り当てられたローカルポートを返す |

`net.tcp_listen()` にポート `0` を指定すると、OS が空きポートを割り当てる。

`tcp_accept(listener, timeout=seconds)` の `timeout` は秒単位の `float`。省略時は無期限、`0.0` は待たずに試行する。有限の非負数とし、処理系で表現できない値も含めて範囲外では `ValueError` を送出する。正の待機時間では、最初の受付試行より前も含め、単調時計の期限までに接続を取得できなければ `TimeoutError` を送出する。タイムアウト後も待ち受けハンドルはそのまま利用できる。

#### 共有 TCP の待ち受け

`net.TcpListener` は、変換せずにワーカーの開始引数として渡せる。複数のワーカーが同じリスナーで接続を受け付ける。各接続は1つのワーカーが取得する。他のワーカーが先に接続を取得した場合は、元の期限まで受付待機を続ける。

`tcp_close()`、`close()`、`with` の終了は、全共有先のリスナーを閉じる。未完了の受付は `NetworkError` になる。受付済みの `net.TcpStream` は独立しており、引き続き利用できる。個別接続の通信エラーを捕捉してもリスナーを閉じない。

正常終了したワーカーが参照を手放しても、ほかの所有者は使い続けられる。最後の参照の解放や、開始引数にリスナーを持つワーカーの異常終了では閉じる。開始失敗時は元の状態を維持する。

[実行例: TCP 固定ワーカープール](../examples/tcp-worker-pool.xbn)

**制約**

- リスナーはチャネルのメッセージ、ワーカーの戻り値、Rust 製外部ライブラリの公開 API に含められない。入れ子の値にも適用する。
- 接続の受付順、ワーカーへの配分、公平性は保証しない。
- リスナーのクローズによって受付済みの接続を強制終了できない。
- 利用者向けのロックやワーカーからのスレッド開始は提供しない。

#### UDP の送受信

UDP では1回の送受信で1つのデータグラムを扱う。空のデータグラムも有効な受信結果とする。

| 関数 | 動作 |
| --- | --- |
| `net.udp_bind(host, port) -> net.UdpSocket` | 指定したアドレスとポートを使う |
| `net.udp_local_port(socket) -> int` | 実際のローカルポート番号を返す |
| `net.udp_send(socket, host, port, data)` | `bytes` を1つのデータグラムとして送る |
| `net.udp_recv(socket) -> net.Datagram` | データグラムの受信を待ち、結果を返す |
| `net.udp_close(socket)` | ソケットを閉じる |

`net.udp_bind()` にポート `0` を指定すると、OS が空きポートを割り当てる。

`net.Datagram` は `data: bytes`、`sender_host: str`、`sender_port: int` を持つ。

#### 共有 UDP ソケット

`net.UdpSocket` を `thread.spawn()` の開始引数に渡せる。変換や利用者によるロックは不要。送信1件と受信1件を並行できる。同じ方向の操作が重なると、後の呼び出しは待機せず `ResourceLimitError` になる。先の操作が終われば再び利用できる。

`udp_close()`、`close()`、`with` の終了は、全共有先のソケットを閉じる。送受信の待機を解除し、未完了の操作は `NetworkError` になる。ポート番号の取得も閉鎖後は失敗する。再度閉じても正常終了する。空のデータグラムを EOF として扱わない。通常の通信エラーだけでは閉じない。

正常終了したワーカーが参照を手放しても、ほかの所有者は使い続けられる。最後の所有者が参照を手放した場合は自動で閉じる。開始引数を受け取ったワーカーが未捕捉例外で終了した場合も閉じる。ワーカーを開始できなかった場合は元のソケットを閉じない。

**制約**

- ソケットをチャネルのメッセージやワーカーの戻り値に含められない。Rust 製外部ライブラリの公開 API にも指定できない。
- データグラムの到達、順序、重複排除は保証しない。
- クローズは OS の同期名前解決を中断しない。解決後に閉鎖を確認し、送信せずに終了する。

#### ネットワークハンドルの共有とクローズ

TCP ストリーム、TCP の待ち受け、UDP ソケットは同じスレッド内の代入で同じハンドルを共有する。これらのハンドルはワーカーの開始引数でも共有できる。閉じた状態はすべての共有先に反映される。閉じたハンドルで送受信や接続の受け付けを行うと `NetworkError` を送出する。閉じたハンドルを再度閉じても正常に終了する。

明示的に閉じていなければ、最後の参照がなくなった時点で自動的に閉じる。TCP の待ち受けを閉じても、すでに受け付けた接続済みのストリームは引き続き使える。

#### ポート番号と読み取りサイズ

`net.tcp_connect()` と `net.udp_send()` の宛先ポートは `1`〜`65535`。`net.tcp_listen()` と `net.udp_bind()` のローカルポートは `0`〜`65535` で、`0` なら OS が割り当てる。範囲外のポート番号には `ValueError` を送出する。

`net.tcp_read(stream, count)` の `count` が負なら `ValueError` を送出する。`count` が `0` なら通信を待たずに空の `bytes` を返す。

### 2.12 `test` — アサーション

テスト関数の検出と実行は [処理系実装設計書の第1章](XBN-DESIGN-0-1.md#1-ビルド開発支援) を参照。

`import test` で利用する。3関数とも戻り値を持たず、成功時に関数自体は出力しない。リリースビルドでも有効。検証に失敗すると呼び出し位置を持つ `AssertionError` を送出する。未捕捉時の終了コードは `1`。

実引数は左から右に一度ずつ評価する。評価中に例外が発生した場合は、その例外を伝播する。

| 関数 | 検証内容 |
| --- | --- |
| `test.assert` | 条件が `true` になること |
| `test.assert_equal` | 通常の `==` の規則で値が等しいこと |
| `test.assert_throws` | コールバックから伝播した例外が指定型に一致すること |

`test.assert(condition: bool, fail_msg: str? = null)` の失敗メッセージの既定値は `アサーションに失敗しました`。

`test.assert_equal(actual, expected, fail_msg: str? = null)` は2つの値を比較する。対象は `byte`、`int`、`float`、`bool`、`str` と、それらの Optional。Optional は `null` とも比較できる。比較可能な型の組み合わせ、混合数値の暗黙変換、NaN の比較は通常の `==` の規則に従う。

`assert_equal` に失敗すると、既定の `値が一致しません` または指定メッセージに比較前の値の表示を添える。文字列は引用符とエスケープで表す。

`test.assert_throws[E](action: func(), fail_msg: str? = null)` は `action` を一度呼び出す。伝播した例外を、明示した標準例外型 `E` と照合する。`Error` はすべての標準例外型に一致する。`action` が正常終了するか、例外型が一致しなければ検証に失敗する。`system.exit()` の終了要求は通常の終了経路へ伝える。

`assert_throws` に失敗すると、既定の `期待した例外が送出されませんでした` または指定メッセージに、期待した型と実際の結果を添える。

`fail_msg` を省略するか `null` を指定すると既定メッセージを使う。空文字列を指定すると既定メッセージを付けず、`assert_equal` と `assert_throws` は実際値と期待値などの詳細だけを記録する。

### 2.13 `string` — 文字列操作

`import string` で文字列を操作する。各関数は元の文字列を変更しない。検索・置換は文字列をそのまま比較し、Unicode 正規化は行わない。

| 関数 | 結果 |
| --- | --- |
| `string.len(text: str) -> int` | Unicode コードポイント数 |
| `string.bytelen(text: str) -> int` | UTF-8 のバイト数 |
| `string.charat(text: str, index: int) -> str` | 指定位置の1コードポイント |
| `string.substr(text: str, start: int, count: int) -> str` | 指定範囲の部分文字列 |
| `string.split(text: str, separator: str) -> str[]` | 分割後の配列（空要素を保持） |
| `string.join(parts: str[], separator: str) -> str` | 区切りを挟んだ文字列 |
| `string.trim(text: str) -> str` | 前後の Unicode 空白を除いた文字列 |
| `string.replace(text: str, old: str, new: str) -> str` | 重ならない一致をすべて置換した文字列 |
| `string.find(text: str, part: str) -> int?` | 最初に一致した位置。なければ `null` |
| `string.starts_with(text: str, prefix: str) -> bool` | 先頭が一致するか |
| `string.ends_with(text: str, suffix: str) -> bool` | 末尾が一致するか |
| `string.upper(text: str) -> str` | Unicode の大文字に変換した文字列 |
| `string.lower(text: str) -> str` | Unicode の小文字に変換した文字列 |

`string.charat()` と `string.substr()` の位置は、先頭の Unicode コードポイントを `0` として数える。コードポイント数は、見た目の1文字に当たる書記素クラスタの数と異なることがある。

- `string.charat()` の位置は `0 <= index < string.len(text)` の範囲で指定する。
- `string.substr()` の開始位置は `0 <= start <= string.len(text)` の範囲で指定する。個数は `0 <= count <= string.len(text) - start` の範囲で指定する。`count` が `0` なら空文字列を返す。

位置や個数が範囲を外れると `IndexError` を送出する。

`find` の位置もコードポイントで数える。空文字列を探すと0を返す。`split` の区切りと `replace` の置換対象には空文字列を指定できない。指定すると `ValueError` を送出する。

`upper` と `lower` の変換は言語や地域に依存しない。変換後のコードポイント数は元と異なる場合がある。

| 式 | 結果 |
| --- | --- |
| `string.len("A😀B")` | `3` |
| `string.bytelen("A😀B")` | `6` |
| `string.charat("A😀B", 1)` | `"😀"` |
| `string.charat("A😀B", 3)` | `IndexError` |
| `string.substr("A😀B", 1, 2)` | `"😀B"` |
| `string.substr("A😀B", 3, 0)` | `""` |
| `string.substr("A😀B", 2, 2)` | `IndexError` |

### 2.14 `gc` — 循環参照の回収

v0.2 の `gc` モジュールは、外部からたどれない循環参照を回収する。普段は自動で進む。どちらの API も呼び出したスレッドの管理対象だけを扱う。`import gc` を書くと、自動回収と同じ作業を手動でも進められる。

- `gc.collect() -> int` は、回収を1回分だけ進め、その回に解放を終えた追跡対象の数を返す。準備や後始末の途中では、保留作業があっても `0` を返す。必要な作業領域を確保できなければ `OverflowError` を送出する。
- `gc.pending() -> bool` は、候補または処理途中の作業が残っているかを返す。ヒープは走査しない。`true` は回収できるオブジェクトがあることまでは示さない。

すべての保留作業を終わらせるには、`gc.collect()` の戻り値ではなく `gc.pending()` で繰り返しを判定する。[実行例](../examples/gc-cycle.xbn)

### 2.15 `base64` — バイト列と Base64 文字列の変換

- `base64.encode(data: bytes) -> str` は、バイト列を [RFC 4648 第4節](https://www.rfc-editor.org/rfc/rfc4648#section-4)の標準 Base64 文字列に変換する。3バイトに満たない末尾には `=` を補う。改行は入れない。
- `base64.decode(text: str) -> bytes` は、標準 Base64 文字列から新しいバイト列を返す。空文字列は空のバイト列に戻す。
- 空白、改行、URL-safe 形式の `-` と `_` は受け付けない。標準アルファベットにない文字、過不足や位置の誤りがある `=`、末尾の未使用ビットがゼロでない入力は `ValueError` になる。たとえば `Zg==` は有効だが、`Zg` と `Zh==` は無効。

組み込みの `encode` と `decode` は UTF-8 の文字列変換に使う。`base64` は UTF-8 で表せないバイト列も扱う。[実行例](../examples/base64-attachment.xbn)

### 2.16 `url` — URL の解析と構成要素の変換

`url.parse(text: str) -> url.Url` は HTTP・HTTPS の絶対 URL を解析する。通信はしない。

| フィールド | 値 |
| --- | --- |
| `scheme: str` | 小文字の `http` または `https` |
| `host: str` | ホスト名または IP アドレス。IPv6 には角括弧が付く |
| `port: int?` | 明示したポート番号。既定ポートも保持し、省略時だけ `null` |
| `path: str` | 符号化されたパス。パスを省略すると `/` |
| `query: str?` | `?` を除くクエリ。省略は `null`、`?` だけなら空文字列 |
| `fragment: str?` | `#` を除くフラグメント。省略は `null`、`#` だけなら空文字列 |

ホストとパスは HTTP モジュールと同じ URL 解析器で正規化する。たとえば `127.1` は `127.0.0.1` になり、国際化ドメイン名は ASCII 表記になる。パス内の `.` と `..` は解決する。これらのドットを `%2e` と書いても同じ。パスやクエリの `%2F` や `%252F` は復号しない。

相対 URL、HTTP・HTTPS 以外のスキーム、ユーザー情報付きの URL は受け付けない。ホストやポートが不正な URL、空白やバックスラッシュなどの補正が必要な URL にも `ValueError` を送出する。

- `url.escape(text: str) -> str` はクエリの値やパスの一区間を符号化する。英数字（ASCII）と `-._~` はそのまま残す。他の文字は UTF-8 の各バイトを大文字の `%HH` にする。空白は `%20`、`+` は `%2B` になる。URL 全体には使わない。値が `.` または `..` だけの場合、パスに連結すると URL の正規化で消えるため、元の値を保持できない。
- `url.unescape(text: str) -> str` は `%HH` を一度だけ復号する。`+` は空白に変換しない。`parse` と `unescape` は、不正な `%HH` や復号後の不正な UTF-8 に `ValueError` を送出する。

[検索 URL を組み立てる例](../examples/url-query.xbn)

### 2.17 `thread` — 独立スレッドと型付きチャネル

`import thread` で、OS スレッドの開始・待ち合わせ・通信を行う。スレッド間の値の受け渡しと終了規則は [言語仕様](XBN-LANGUAGE-SPEC.md#64-スレッド) を参照。

#### 開始と待ち合わせ

| API | 動作 |
| --- | --- |
| `thread.spawn(function)` | 引数を指定せず関数を開始する |
| `thread.spawn(function, value)` | 引数を1つ指定して関数を開始する |
| `handle.join()` | 終了を待って結果を受け取る |
| `handle.join(timeout=seconds)` | 待機時間を指定して結果を受け取る |

開始先の型引数を指定する場合は `thread.spawn(identity[int], 10)` のように関数名に書く。引数名は `function` と `value`。名前付き引数の例は `thread.spawn(function=square, value=3)`。

`spawn()` は `thread.Thread[T]` を返す。戻り値がない関数では `thread.Thread[void]` を返す。`join()` は正常終了した関数の戻り値を返す。戻り値がない場合は値を返さない。異常終了したワーカーの例外は元の型、メッセージ、発生位置、呼び出し履歴を再現して送出する。

結果またはその例外を受領できるのは一度だけ。ハンドルの別名からも二重受領を `ValueError` で拒否する。ただし、タイムアウトした場合は未受領のままなので再試行できる。

[実行例: 二つの計算を並列に実行する](../examples/thread-squares.xbn)

#### ワーカー数と状態

| API | 動作 |
| --- | --- |
| `thread.MAX_THREADS: int` | 読み取り専用の上限。値は64 |
| `thread.count() -> int` | 現在のワーカー数を返す |
| `handle.state() -> thread.State` | ワーカーの状態を返す |

主スレッドを除き、同時に存在できるワーカーはプロセス全体で64本。CPU の数によって上限を変えない。開始処理中に予約した枠も数える。上限に達した場合は `ResourceLimitError` を送出し、空きができるまで待たない。上限以外のコピー・開始失敗は既存の例外体系に従い、予約した枠を解放する。

ワーカーの後始末が完了すると、正常・異常終了を問わず枠を解放する。終了済みのハンドルを保持していても `count()` に含めない。枠の解放に `join()` は不要である。

| 状態 | 意味 |
| --- | --- |
| `thread.State.Running` | 起動中、実行中、または待機中 |
| `thread.State.Completed` | 正常終了し、後始末も完了した |
| `thread.State.Failed` | 異常終了し、後始末も完了した |

終了状態と枠の解放は整合させる。`count()` と `state()` はワーカーの終了を待たず、呼び出した時点の情報を返す。その直後に状態は変わり得る。`count()` は次の `spawn()` の成功を保証しない。`state()` は結果を消費せず、`join()` の前後で同じ終了状態を返す。タイムアウトも状態を変えない。

#### 型付きチャネル

`thread.Channel[T]` は通信経路を作り、送信権限と受信権限を取り出すための値。型引数 `T` がメッセージの型を定める。

| API | 動作 |
| --- | --- |
| `thread.channel[T](capacity)` | 正の容量を持つチャネルを生成する |
| `ch.take_sender()` | `thread.Sender[T]` を取り出す |
| `ch.take_receiver()` | `thread.Receiver[T]` を取り出す |
| `tx.send(value, timeout=seconds)` | 値をコピーして送信する |
| `rx.receive(timeout=seconds)` | 受信した値を返す |
| `tx.close()` | 送信端点を閉じる |
| `rx.close()` | 受信端点を閉じる |

容量は正の整数で、範囲外では `ValueError` を送出する。生成直後の `ch` は双方の権限を保持する。端点を取り出せるのは各方向で一度だけで、取り出した権限を `ch` は保持しない。二度目の取り出しには `ValueError` を送出する。取り出していない権限は `ch` の解放時に解放する。

同じスレッド内の端点の代入、および `ch` の代入は同じ状態を参照する。ワーカーへの開始引数として渡す端点は独立した権限を持つ。開始に失敗した場合は新しく確保した権限を解放する。閉じた端点は渡せない。

満杯での送信、空のキューからの受信は処理可能になるまで待つ。送信済みの値は先入れ先出し（FIFO）で受信する。同時に到達した操作間の順序は保証しない。

`close()` は自分の端点とその別名を閉じる。他の端点には影響しない。繰り返し閉じても結果は変わらない。閉じた端点での送受信には `ValueError` を送出する。

#### 通信相手の消失

正常・異常終了、明示クローズ、参照の解放、GC によって最後の権限がなくなった場合、相手側の待機を解除する。

- 最後の送信権限がなくなると受信側を起こす。キューの残りを順に返し、空になった後の受信では `EOFError` を送出する。
- 最後の受信権限がなくなると送信側を起こす。待機中と以後の送信で `ValueError` を送出し、残っているキューの値を解放する。

最後の権限を失った方向に、新しい権限を取得することはできない。同じ方向の権限が残っている間や GC の回収前には、相手側の待機を自動で解除しない。

[実行例: チャネルで値を送受信する](../examples/thread-channel.xbn)

#### タイムアウト

`send()`、`receive()`、`join()` は待機時間を省略できる。省略時には無期限に待つ。秒単位の `float` とし、`0.0` は待たずに試行する。負数、NaN、無限大、処理系で表現できない待機時間には `ValueError` を送出する。待機前に指定値を検査する。

待機時間にはコピーや値の復元時間を含めない。単調時計で定めた期限は、通知や再待機で延長しない。期限切れの場合は `TimeoutError` を送出する。

| 操作 | 期限切れの場合 |
| --- | --- |
| `send()` | 値を送信せず、送信用データを解放する |
| `receive()` | キューの値を消費しない |
| `join()` | ワーカーの結果を消費しない |

成功・クローズ・相手側の消失・ワーカー終了と期限切れが競合した場合は、同期処理の中で成功、終了エラー、タイムアウトのいずれかを確定する。時間切れ後にその操作が送受信や結果受領を行うことはない。

#### コピーの失敗

コピーの途中状態は公開しない。開始引数の復元に失敗した場合は、ワーカーを終了してから開始元へ例外を通知する。送信用コピーに失敗した場合は送信しない。受信値の復元に回復可能な失敗が起きた場合はメッセージを消費しない。回復可能な失敗では確保済みの資源を解放する。

[実行例: ワーカーに配列をコピーする](../examples/thread-copy.xbn)

#### 制約

- チャネル端点は `with`、組み込みの `is_closed()` の対象外とする。
- メッセージ型には、チャネル端点、`Channel[T]`、`net.TcpStream`、`net.TcpListener`、`net.UdpSocket` を含められない。ワーカーの戻り値にも含められない。
- 開始用 API は `spawn()` のみとし、`try_spawn()` や失敗時に `null` を返す形式は設けない。
- `thread.spawn()` は実行プログラムに限る。ローカルモジュールでは利用できるが、XBN 製外部ライブラリ（`--emit=lib`）では使えない。
- 最大ワーカー数の変更、OS の内部的な待機状態の識別はできない。
- タイムアウトによるワーカーの強制停止、外部 I/O の中断は行わない。
- 送信・受信権限が残る間の待機解除や一般のデッドロック検出は保証しない。
- メモリ不足など、処理系が回復できない失敗については再試行・解放を保証しない。

## 3. 詳細仕様が残る項目

- 各モジュールの API の詳細と、日時の細部。
