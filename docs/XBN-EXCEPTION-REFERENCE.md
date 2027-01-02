# XBN 標準例外リファレンス v0.2（ベータ）

標準例外13種のコンストラクターを収録する。各コンストラクターは例外値を生成し、`throw` がその値を送出する。`catch e: Error` はすべての標準例外を捕捉する。捕捉順や `finally` の規則は [言語仕様書の「例外と診断」](XBN-LANGUAGE-SPEC.md#61-例外と診断) を参照。

## 目次

- [`Error`](#error)
- [`FileError`](#fileerror)
- [`NetworkError`](#networkerror)
- [`ProcessError`](#processerror)
- [`ValueError`](#valueerror)
- [`IndexError`](#indexerror)
- [`KeyError`](#keyerror)
- [`ZeroDivisionError`](#zerodivisionerror)
- [`OverflowError`](#overflowerror)
- [`EOFError`](#eoferror)
- [`AssertionError`](#assertionerror)
- [`TimeoutError`](#timeouterror)
- [`ResourceLimitError`](#resourcelimiterror)

## 例外コンストラクター

### `Error`

**関数名**　`Error`

**モジュール名**　組み込み

**関数の書式**

```text
Error(message: str) -> Error
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　Error 型の例外値。

**機能説明**　一般的なエラーを表す例外値を生成する。送出は `throw` で行う。

**サンプルコード**

```basic
func main()
    try
        throw Error("example")
    catch err: Error
        print("Error を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
Error を捕捉
```

### `FileError`

**関数名**　`FileError`

**モジュール名**　組み込み

**関数の書式**

```text
FileError(message: str) -> FileError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　FileError 型の例外値。

**機能説明**　ファイル操作の失敗を表す例外値を生成する。送出は `throw` で行う。`files.copy` と `files.rename` では宛先が存在するときにも発生する。

**サンプルコード**

```basic
func main()
    try
        throw FileError("example")
    catch err: FileError
        print("FileError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
FileError を捕捉
```

### `NetworkError`

**関数名**　`NetworkError`

**モジュール名**　組み込み

**関数の書式**

```text
NetworkError(message: str) -> NetworkError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　NetworkError 型の例外値。

**機能説明**　通信操作の失敗を表す例外値を生成する。送出は `throw` で行う。

**サンプルコード**

```basic
func main()
    try
        throw NetworkError("example")
    catch err: NetworkError
        print("NetworkError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
NetworkError を捕捉
```

### `ProcessError`

**関数名**　`ProcessError`

**モジュール名**　組み込み

**関数の書式**

```text
ProcessError(message: str) -> ProcessError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　ProcessError 型の例外値。

**機能説明**　プロセス操作の失敗を表す例外値を生成する。送出は `throw` で行う。

**サンプルコード**

```basic
func main()
    try
        throw ProcessError("example")
    catch err: ProcessError
        print("ProcessError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
ProcessError を捕捉
```

### `ValueError`

**関数名**　`ValueError`

**モジュール名**　組み込み

**関数の書式**

```text
ValueError(message: str) -> ValueError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　ValueError 型の例外値。

**機能説明**　値やデータの形式の不正を表す例外値を生成する。送出は `throw` で行う。

[`base64.decode`](XBN-LIBRARY-REFERENCE.md#base64decode) は、入力が標準 Base64 形式でないときにこの例外を送出する。

[`url.parse`](XBN-LIBRARY-REFERENCE.md#urlparse) は、受け付けない URL にこの例外を送出する。`url.parse` と [`url.unescape`](XBN-LIBRARY-REFERENCE.md#urlunescape) は、不正なパーセント符号化や復号後の不正な UTF-8 にもこの例外を送出する。

正規表現のパターンが不正なときは、そのパターンを受け取った `regex` の関数がこの例外を送出する。一致がないだけでは例外にならない。

`system.sleep(seconds)` は、秒数が負数、NaN、無限大、または 2 の 64 乗以上のときにこの例外を送出する。

`math.clamp(x, min, max)` は下限が上限を超える場合、この例外を送出する。

`sort` は NaN を含む配列を変更せずに、この例外を送出する。

`files.read_line` と `files.lines` では、読み込んだ行が不正な UTF-8 のときに発生する。標準関数では、`string.split` の区切りや `string.replace` の置換対象が空文字列のときにこの例外が発生する。

**サンプルコード**

```basic
func main()
    try
        throw ValueError("example")
    catch err: ValueError
        print("ValueError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
ValueError を捕捉
```

### `IndexError`

**関数名**　`IndexError`

**モジュール名**　組み込み

**関数の書式**

```text
IndexError(message: str) -> IndexError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　IndexError 型の例外値。

**機能説明**　添字や範囲の不正を表す例外値を生成する。送出は `throw` で行う。

**サンプルコード**

```basic
func main()
    try
        throw IndexError("example")
    catch err: IndexError
        print("IndexError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
IndexError を捕捉
```

### `KeyError`

**関数名**　`KeyError`

**モジュール名**　組み込み

**関数の書式**

```text
KeyError(message: str) -> KeyError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　KeyError 型の例外値。

**機能説明**　必要なキーの欠損を表す例外値を生成する。送出は `throw` で行う。

**サンプルコード**

```basic
func main()
    try
        throw KeyError("example")
    catch err: KeyError
        print("KeyError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
KeyError を捕捉
```

### `ZeroDivisionError`

**関数名**　`ZeroDivisionError`

**モジュール名**　組み込み

**関数の書式**

```text
ZeroDivisionError(message: str) -> ZeroDivisionError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　ZeroDivisionError 型の例外値。

**機能説明**　整数のゼロ除算を表す例外値を生成する。送出は `throw` で行う。

**サンプルコード**

```basic
func main()
    try
        throw ZeroDivisionError("example")
    catch err: ZeroDivisionError
        print("ZeroDivisionError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
ZeroDivisionError を捕捉
```

### `OverflowError`

**関数名**　`OverflowError`

**モジュール名**　組み込み

**関数の書式**

```text
OverflowError(message: str) -> OverflowError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　OverflowError 型の例外値。

**機能説明**　数値または格納サイズのオーバーフローを表す例外値を生成する。送出は `throw` で行う。

**サンプルコード**

```basic
func main()
    try
        throw OverflowError("example")
    catch err: OverflowError
        print("OverflowError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
OverflowError を捕捉
```

### `EOFError`

**関数名**　`EOFError`

**モジュール名**　組み込み

**関数の書式**

```text
EOFError(message: str) -> EOFError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　EOFError 型の例外値。

**機能説明**　入力の終了を表す例外値を生成する。`input()` が入力の終端に達した場合、およびチャネルの最後の送信権限が消失し、キューが空になった後の受信で送出する。明示的な送出には `throw` を使う。

**サンプルコード**

```basic
func main()
    try
        throw EOFError("example")
    catch err: EOFError
        print("EOFError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
EOFError を捕捉
```

### `AssertionError`

**関数名**　`AssertionError`

**モジュール名**　組み込み

**関数の書式**

```text
AssertionError(message: str) -> AssertionError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　AssertionError 型の例外値。

**機能説明**　検証失敗を表す例外値を生成する。明示的な送出には `throw` を使う。標準モジュール `test` も、検証が失敗した場合にこの型を送出する。

**サンプルコード**

```basic
func main()
    try
        throw AssertionError("検証失敗")
    catch err: AssertionError
        print("AssertionError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
AssertionError を捕捉
```

### `TimeoutError`

**関数名**　`TimeoutError`

**モジュール名**　組み込み

**関数の書式**

```text
TimeoutError(message: str) -> TimeoutError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　TimeoutError 型の例外値。

**機能説明**　チャネルの送受信、ワーカーの待ち合わせ、TCPの接続受け付けで指定した待機時間を超えたことを表す例外値を生成する。HTTP 通信のタイムアウトは従来どおり `NetworkError` とする。明示的な送出には `throw` を使う。

**サンプルコード**

```basic
func main()
    try
        throw TimeoutError("待機時間を超過")
    catch err: TimeoutError
        print("TimeoutError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
TimeoutError を捕捉
```

### `ResourceLimitError`

**関数名**　`ResourceLimitError`

**モジュール名**　組み込み

**関数の書式**

```text
ResourceLimitError(message: str) -> ResourceLimitError
```

**引数**

- `message` — 例外に記録するメッセージ。

**戻り値**　ResourceLimitError 型の例外値。

**機能説明**　資源の上限に達したことを表す例外値を生成する。`thread.spawn()` は同時ワーカー数の上限に達すると、この型を送出する。`input()` と `read_line()` は別スレッドが標準入力を読み取り中の場合に送出する。TCP 接続や UDP ソケットで受信同士、送信同士が競合した場合にも送出する。明示的な送出には `throw` を使う。

**サンプルコード**

```basic
func main()
    try
        throw ResourceLimitError("ワーカー数の上限")
    catch err: ResourceLimitError
        print("ResourceLimitError を捕捉")
    endtry
endfunc
```

**サンプルコードの実行結果**

```text
ResourceLimitError を捕捉
```
