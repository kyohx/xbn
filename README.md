# XBN - a programming language

XBN は、[X-BASIC](https://ja.wikipedia.org/wiki/X-BASIC) の文法をモチーフにした、静的型付けのコンパイル型プログラミング言語です。`if ... endif` や `for ... next` でブロックを記述し、ネイティブコードにコンパイルします。Python のように、実行時のエラーを型ごとに捕捉し、`finally` で後処理できます。

**現在は v0.1.19 のベータ版です。** 正式版に向けて、言語仕様や標準ライブラリ、CLI は変更されることがあります。

## コード例

実行は `func main()` から始まります。次の例では、負の件数を `ValueError` として送出し、呼び出し元で捕捉します。

```basic
func parse_count(text: string) -> int
    let count = int(text)
    if count < 0 then
        throw ValueError("件数には0以上を指定してください")
    endif
    return count
endfunc

func main()
    try
        print(parse_count("-1"))
    catch e: ValueError
        print("件数が不正です")
    finally
        print("処理を終了しました")
    endtry
endfunc
```

## 言語仕様の概要

| 項目 | 概要 |
| --- | --- |
| 構文 | ソースファイルの拡張子は `.xbn`。文は原則として改行で区切ります。 |
| 型と宣言 | `let` で変数、`const` でコンパイル時定数を宣言します。型注釈と型推論を使えます。基本型は `int`、`float`、`bool`、`byte`、`string`、`bytes` です。 |
| データ構造 | 配列、辞書、集合、構造体、列挙型、`T?` で表す Optional 型を使えます。 |
| 関数とモジュール | 関数値、オーバーロード、デフォルト引数、ジェネリック関数を扱えます。`import 名前` でローカルの `名前.xbn` や標準モジュールを読み込みます。 |
| 例外 | `throw` で送出し、`try ... catch ... finally ... endtry` で処理します。未捕捉例外の診断には発生位置と呼び出し履歴が含まれます。 |
| 標準ライブラリ | ファイル操作、JSON、正規表現、日時、HTTP/HTTPS、TCP/UDP、テスト用アサーションなどを提供します。 |

## コンパイラのビルドと実行

Linux GNU または macOS で Rust 1.100.0 と C ツールチェーン（`cc`）を使います。macOS では Xcode Command Line Tools の `cc` と SDK を使います。リポジトリのルートで [最小サンプル](examples/hello.xbn) をビルドすると、実行結果は `30` になります。

```sh
# macOS では Rust と cc が同じ最小 OS バージョンを使うようにします。
if [ "$(uname -s)" = Darwin ]; then
    deployment_target=$(rustc --print deployment-target)
    export MACOSX_DEPLOYMENT_TARGET="${deployment_target#MACOSX_DEPLOYMENT_TARGET=}"
fi

cargo build --locked -p xbn
runtime_build=$(cargo rustc --locked -p xb-runtime -- --print native-static-libs 2>&1) || {
    printf '%s\n' "$runtime_build" >&2
    exit 1
}
native_libs=$(printf '%s\n' "$runtime_build" | sed -n 's/^note: native-static-libs: //p')
# macOS の cc は libSystem を自動でリンクします。
if [ "$(uname -s)" = Darwin ]; then
    native_libs=$(printf '%s\n' "$native_libs" | sed -E 's/(^| )-lSystem( |$)/ /')
fi
target/debug/xbn build --emit=obj examples/hello.xbn -o target/hello.o
cc target/hello.o target/debug/libxb_runtime.a $native_libs -o target/hello
./target/hello
```

macOS では `cargo test --workspace --locked` と `sh tests/smoke.sh` でネイティブビルドを検証できます。Linux ARM64 のテストは `docker compose run --rm -T test`、Linux x86-64 のテストは `XBN_TEST_ARCH=amd64 docker compose run --rm -T test` で実行できます。

### Linux で単体配布用の xbn をビルド

Linux の ARM64 または x86-64 で、Rust GNU ツールチェーンと `musl-gcc` を用意します。単体配布用の `xbn` は、Rust 付属の LLD と musl 向けの XBN ランタイムを埋め込みます。

```sh
host=$(rustc -vV | sed -n 's/^host: //p')
rustup target add "${host%-gnu}-musl"
sh scripts/build-linux-standalone.sh
```

`target/standalone/xbn` を同じ CPU の GNU/Linux 環境に配布します。配布先では Rust、C コンパイラ、リンカ、別置きの XBN ランタイムのインストールは不要です。配布用 `xbn` と内蔵リンカは GNU/Linux の共有ライブラリを使います。リンカは実行可能な一時ディレクトリに展開します。

```sh
target/standalone/xbn build examples/hello.xbn -o ./hello
./hello
```

`-o` を省くと、入力ファイルと同じディレクトリに拡張子を除いた名前で実行ファイルを保存します。生成物は musl と XBN ランタイムを静的にリンクします。`--emit=obj` も引き続き使えます。

### macOS で単体配布用の xbn をビルド

Apple Silicon または Intel Mac で、対応する Rust ツールチェーン、Command Line Tools または Xcode、Python 3 を用意します。

```sh
sh scripts/build-macos-standalone.sh
target/standalone/xbn build examples/hello.xbn -o ./hello
./hello
```

生成した `target/standalone/xbn` を同じ CPU の Mac に配布します。配布先では SDK、Command Line Tools、Rust、別置きの XBN ランタイムは不要です。`xbn build` は内蔵リンカを一時ディレクトリで実行します。生成物には XBN ランタイムを静的にリンクし、macOS 標準の共有ライブラリを使います。

### ソースコードを検査

```sh
target/debug/xbn check examples/hello.xbn
```

`xbn check` は、`func main()` を持つファイルと、そのファイルから `import` でたどれる依存先の構文と型を検査し、名前を解決します。検査が通れば何も出力せずに終了します。エラーがあれば、最初の診断を標準エラーに表示して終了コード `1` を返します。

### XBN プログラムをその場で実行

```sh
cargo build --locked -p xbn -p xb-runtime
target/debug/xbn run examples/hello.xbn
```

`xbn run` は `func main()` を持つソースをコンパイルして実行します。ファイル名の後に渡した引数は `env.args()` で取得できます。標準入出力、作業ディレクトリ、環境変数を引き継ぎ、終了コードはプログラムと同じです。

リンクには `cc` と、`xbn` と同じバージョンの `libxb_runtime.a` が必要です。既定では実行中の `xbn` と同じディレクトリから読み込みます。別の場所にある場合は環境変数 `XBN_RUNTIME` でアーカイブのパスを指定します。

### ソースコードの整形

`target/debug/xbn fmt examples/hello.xbn` は指定ファイルを整形して上書きします。インデントはスペース4文字です。構文エラーがある場合は位置を表示し、ファイルを変更せずに終了します。

### XBN のテストを実行

```sh
cargo build --locked -p xbn -p xb-runtime
target/debug/xbn test tests/fixtures/smoke
target/debug/xbn test tests/fixtures/smoke/test-module/test_assertions.xbn
```

`xbn test` は `test_*.xbn` を対象にし、ディレクトリを指定すると配下を再帰的に探索します。引数を省略するとカレントディレクトリを探索します。各テストは引数のない `test_*` 関数として定義し、`import test` のアサーションで結果を検証します。

```basic
' test_math.xbn
import test

func test_addition()
    test.assert_equal(2 + 3, 5)
endfunc
```

収集件数を表示し、ファイルごとに `.`（成功）、`F`（失敗）、`E`（エラー）と進捗率を表示します。テストは関数ごとに別プロセスで実行します。

`xbn test --quiet [パス]` は収集件数と進捗を省き、失敗の診断と最終集計だけを表示します。

最後に失敗したテストの出力と集計結果を表示します。失敗やコンパイルエラーがあれば終了コードは `1` です。

ランタイムとリンカの要件は `xbn run` と共通です。

## ベータ版の制限

- **対象環境**: `xbn` は Linux GNU 向けに ELF、macOS 向けに Mach-O のオブジェクトを出力します。CPU は `xbn` をビルドした環境の ARM64 または x86-64 です。Windows 向けの実行ファイル生成と、`xbn` からのクロスコンパイルは未対応です。
- **ビルドツール**: 単体配布用の Linux・macOS 版は `xbn build` で実行ファイルを生成できます。`xbn run`、`xbn test` には外部の `cc` が必要です。パッケージ管理は未実装です。
- **言語機能**: 実行は同期・単一スレッドです。非同期処理、FFI、ラムダ式・クロージャ、ユーザー定義の例外型は未実装です。
- **メモリ管理**: 参照カウントを使います。循環参照の自動回収は未実装です。
- **グラフィックスと音声**: 描画、スプライト、サウンドのモジュールは未実装です。

## ドキュメントとサンプル

- [言語仕様](docs/XBN-LANGUAGE-SPEC.md) · [標準例外リファレンス](docs/XBN-EXCEPTION-REFERENCE.md)
- [標準ライブラリ仕様](docs/XBN-STANDARD-LIBRARY.md) · [関数リファレンス](docs/XBN-LIBRARY-REFERENCE.md)
- [処理系実装設計書](docs/XBN-DESIGN-0-1.md) · [v0.2.0 の設計案](docs/XBN-DESIGN-0-2.md)
- [挿入ソート](examples/insertion-sort.xbn) · [気象庁の天気予報 CLI](examples/weather.xbn)
