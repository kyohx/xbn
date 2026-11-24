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
| 型と宣言 | `let` で変数、`const` でコンパイル時定数を宣言します。型注釈と型推論を使えます。 |
| 基本型 | `int`、`float`、`bool`、`byte`、`string`、`bytes` を使えます。 |
| データ構造 | 配列、辞書、集合、構造体、列挙型、`T?` で表す Optional 型を使えます。 |
| 関数 | 関数値、オーバーロード、デフォルト引数、ジェネリック関数を扱えます。 |
| モジュール | `import 名前` でローカルの `名前.xbn` や標準モジュールを読み込みます。 |
| 例外 | `throw` で送出し、`try ... catch ... finally ... endtry` で処理します。 |
| 未捕捉例外 | 診断には発生位置と呼び出し履歴が含まれます。 |
| 標準ライブラリ | ファイル操作、JSON、正規表現、日時、HTTP/HTTPS、TCP/UDP、テスト用アサーションなどを提供します。 |

## コンパイラのビルド方法

ビルドコマンドはリポジトリのルートで実行します。対象は Linux GNU と macOS の ARM64・x86-64 で、Rust 1.100.0 と C ツールチェーンを使います。macOS では Command Line Tools または Xcode を用意します。

### 開発用ビルド

ソースを検査・整形したり、外部リンカを使って実行・テストしたりする場合は、コンパイラとランタイムをビルドします。

```sh
if [ "$(uname -s)" = Darwin ]; then
    deployment_target=$(rustc --print deployment-target)
    export MACOSX_DEPLOYMENT_TARGET="${deployment_target#MACOSX_DEPLOYMENT_TARGET=}"
fi

cargo build --locked -p xbn -p xb-runtime
```

生成先は `target/debug/xbn` と `target/debug/libxb_runtime.a` です。macOS では環境変数で Rust と `cc` の最小 OS バージョンを揃えます。

### 単体配布用ビルド

実行ファイルを生成する `xbn build` を使う場合は、内蔵リンカとランタイムを含む単体配布用のコンパイラを作ります。どちらの OS でも生成先は `target/standalone/xbn` です。

#### Linux

Rust GNU ツールチェーンに加え、`musl-gcc` とホスト CPU 向けの Rust musl ターゲットを用意します。

```sh
host=$(rustc -vV | sed -n 's/^host: //p')
rustup target add "${host%-gnu}-musl"
sh scripts/build-linux-standalone.sh
```

配布先は同じ CPU の GNU/Linux 環境です。配布用の `xbn` と内蔵リンカは GNU/Linux の共有ライブラリを使います。生成したプログラムは musl と XBN ランタイムを静的にリンクします。

#### macOS

ホスト CPU 向けの Rust ツールチェーンに加え、Python 3 を用意します。

```sh
sh scripts/build-macos-standalone.sh
```

配布先は同じ CPU の Mac です。生成したプログラムは XBN ランタイムを静的にリンクし、macOS 標準の共有ライブラリを使います。

### PATH の設定

開発用の `xbn` を使うシェルでは、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/debug:$PATH"
```

単体配布用の `xbn` を使う場合は、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/standalone:$PATH"
```

### 処理系のテスト

- macOS では `cargo test --workspace --locked` と `sh tests/smoke.sh` を実行します。
- Linux ARM64 では `docker compose run --rm -T test` を実行します。
- Linux x86-64 では `XBN_TEST_ARCH=amd64 docker compose run --rm -T test` を実行します。

## CLI の使い方

例はリポジトリのルートで実行します。使う `xbn` を [PATH に追加](#path-の設定) してから実行してください。各コマンドの引数は `--help`、コンパイラのバージョンは `--version` で確認できます。

```sh
xbn --help
xbn --version
```

### 実行ファイルを生成する

`xbn build` には単体配布用のコンパイラを使います。このビルド方法では、配布先で Rust、C コンパイラ、外部リンカ、別置きの XBN ランタイムを用意する必要はありません。macOS の配布先では SDK や Command Line Tools も不要です。内蔵リンカは実行可能な一時ディレクトリに展開します。

```sh
xbn build examples/hello.xbn -o ./hello
./hello
```

[最小サンプル](examples/hello.xbn)の出力は `30` です。`-o` を省くと、入力と同じディレクトリに拡張子を除いた名前で保存します。

### オブジェクトファイルを生成する

`xbn build --emit=obj` は、Linux GNU では ELF、macOS では Mach-O のオブジェクトファイルを生成します。開発用と単体配布用の両方で使えます。`-o` を省くと、入力の拡張子を `.o` に変えた名前で保存します。

```sh
xbn build --emit=obj examples/hello.xbn -o target/hello.o
```

外部リンカで実行ファイルを作る場合は、開発用ビルドを実行したシェルで、オブジェクトとランタイムを `cc` に渡します。

```sh
runtime_build=$(cargo rustc --locked -p xb-runtime -- --print native-static-libs 2>&1) || {
    printf '%s\n' "$runtime_build" >&2
    exit 1
}
native_libs=$(printf '%s\n' "$runtime_build" | sed -n 's/^note: native-static-libs: //p')
# macOS の cc は libSystem を自動でリンクします。
if [ "$(uname -s)" = Darwin ]; then
    native_libs=$(printf '%s\n' "$native_libs" | sed -E 's/(^| )-lSystem( |$)/ /')
fi
cc target/hello.o target/debug/libxb_runtime.a $native_libs -o target/hello
./target/hello
```

### ソースコードを検査・整形する

```sh
xbn check examples/hello.xbn
xbn fmt examples/hello.xbn
```

`check` は `func main()` を持つファイルと、そのファイルの依存先を検査します。成功時は何も表示せず、失敗時は最初の診断を標準エラーに表示して終了コード `1` を返します。

`fmt` は指定ファイルをスペース4文字でインデントし、上書きします。構文エラーがある場合は位置を表示し、ファイルを変更せずに終了します。

### ソースをその場で実行する

`run` と `test` の例では開発用の `xbn` を使います。リンクには `cc` と、`xbn` と同じバージョンの `libxb_runtime.a` が必要です。既定では `xbn` と同じディレクトリのランタイムを読みます。別の場所にある場合は、環境変数 `XBN_RUNTIME` にアーカイブのパスを指定します。

```sh
xbn run examples/hello.xbn
```

`run` は `func main()` を持つソースを一時ディレクトリでコンパイルして実行します。入力ファイルの後に渡した引数は `env.args()` で取得できます。子プロセスは標準入出力、作業ディレクトリ、環境変数を引き継ぎます。正常終了と `system.exit()` の終了コードは呼び出し元に返します。

### XBN のテストを実行する

```sh
xbn test tests/fixtures/smoke
xbn test --quiet tests/fixtures/smoke/test-module/test_assertions.xbn
```

`test` は `test_*.xbn` を対象にします。ディレクトリを指定すると配下を再帰的に探索し、パスを省くとカレントディレクトリを探索します。引数のない `test_*` 関数をテストとして定義します。

```basic
' test_math.xbn
import test

func test_addition()
    test.assert_equal(2 + 3, 5)
endfunc
```

収集件数を表示し、テスト関数はそれぞれ別プロセスで実行します。ファイルごとに `.`（成功）、`F`（失敗）、`E`（エラー）と進捗率を表示し、最後に失敗時の出力と集計を表示します。`--quiet` では失敗の診断と最終集計を表示します。テストの失敗、コンパイルエラー、テスト0件では終了コード `1` を返します。

## ベータ版の制限

- **対象環境**: `xbn` は Linux GNU 向けに ELF、macOS 向けに Mach-O のオブジェクトを出力します。CPU は `xbn` をビルドした環境の ARM64 または x86-64 です。Windows 向けの実行ファイル生成と、`xbn` からのクロスコンパイルは未対応です。
- **パッケージ管理**は未実装です。
- **言語機能**: 実行は同期・単一スレッドです。非同期処理、FFI、ラムダ式・クロージャ、ユーザー定義の例外型は未実装です。
- **メモリ管理**: 参照カウントを使います。循環参照の自動回収は未実装です。
- **グラフィックスと音声**: 描画、スプライト、サウンドのモジュールは未実装です。

## ドキュメントとサンプル

- [言語仕様](docs/XBN-LANGUAGE-SPEC.md) · [標準例外リファレンス](docs/XBN-EXCEPTION-REFERENCE.md)
- [標準ライブラリ仕様](docs/XBN-STANDARD-LIBRARY.md) · [関数リファレンス](docs/XBN-LIBRARY-REFERENCE.md)
- [処理系実装設計書](docs/XBN-DESIGN-0-1.md) · [v0.2.0 の設計案](docs/XBN-DESIGN-0-2.md)
- [挿入ソート](examples/insertion-sort.xbn) · [気象庁の天気予報 CLI](examples/weather.xbn)
