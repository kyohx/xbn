# XBN CLI の使い方

例はリポジトリのルートで実行します。`xbn` のあるディレクトリを `PATH` に追加してください。ソースから用意する場合は [ビルド手順](BUILD.md)を参照してください。

`xbn --help` でコマンド一覧と引数を、`xbn --version` でコンパイラのバージョンを確認できます。

```sh
xbn --help
xbn --version
```

## 実行ファイルを生成する

実行ファイルを生成する `xbn build` には、単体配布用の `xbn` を使います。

```sh
xbn build examples/hello.xbn -o ./hello
./hello
```

[最小サンプル](../examples/hello.xbn)の出力は `30` です。`-o` を省くと、入力と同じディレクトリに拡張子を除いた名前で保存します。

## オブジェクトファイルを生成する

`xbn build --emit=obj` は、Linux GNU では ELF、macOS では Mach-O のオブジェクトファイルを生成します。開発用と単体配布用の両方で使えます。`-o` を省くと、入力の拡張子を `.o` に変えた名前で保存します。

```sh
xbn build --emit=obj examples/hello.xbn -o ./hello.o
```

[外部リンカを使う手順](BUILD.md#外部リンカでリンクする)も参照できます。

## ソースコードを検査・整形する

`check` と `fmt` は、単体配布用の `xbn` でも使えます。

```sh
xbn check examples/hello.xbn
xbn fmt examples/hello.xbn
```

`check` は `func main()` を持つファイルと、そのファイルの依存先を検査します。成功時は何も表示せず、失敗時は最初の診断を標準エラーに表示して終了コード `1` を返します。

`fmt` は指定ファイルをスペース4文字でインデントし、上書きします。構文エラーがある場合は位置を表示し、ファイルを変更せずに終了します。

## ソースをその場で実行する

`run` と `test` はリンクに `cc` と、`xbn` と同じバージョンの `libxb_runtime.a` を使います。既定では `xbn` と同じディレクトリからランタイムを読みます。別の場所に置く場合は、環境変数 `XBN_RUNTIME` にアーカイブのパスを指定します。 [ランタイムのビルド手順](BUILD.md#開発用ビルド)

```sh
xbn run examples/hello.xbn
```

`run` は `func main()` を持つソースを一時ディレクトリでコンパイルして実行します。入力ファイルの後に渡した引数は `env.args()` で取得できます。子プロセスは標準入出力、作業ディレクトリ、環境変数を引き継ぎます。正常終了と `system.exit()` の終了コードは呼び出し元に返します。

## XBN のテストを実行する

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
