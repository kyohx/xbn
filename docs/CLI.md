# XBN CLI の使い方

例はリポジトリのルートで実行します。`xbn` のあるディレクトリを `PATH` に追加してください。ソースから用意する場合は [ビルド手順](BUILD.md)を参照してください。

`xbn --help` でコマンド一覧と引数を、`xbn --version` でコンパイラのバージョンを確認できます。

```sh
xbn --help
xbn --version
```

## 整数オーバーフロー検査

`build`、`run`、`test`、`check` では、入力の前に `--overflow-checks=on` または `--overflow-checks=off` を一度だけ指定できる。既定は `on` で、整数演算のオーバーフロー時に `OverflowError` を送出する。`off` では対象の整数演算が64ビットの範囲で折り返す。指定は読み込むモジュールにも適用され、`check` も同じ設定で例外経路を解析する。[演算の規則](XBN-LANGUAGE-SPEC.md#31-演算と代入)

```sh
xbn check --overflow-checks=off examples/hello.xbn
xbn build --emit=obj --overflow-checks=off examples/hello.xbn -o ./hello.o
xbn run --overflow-checks=off examples/hello.xbn
xbn test --quiet --overflow-checks=on tests/fixtures/smoke/test-module/test_assertions.xbn
```

`run` では、入力ファイルの後に置いた `--overflow-checks=off` はプログラムの引数になる。`--` を省略した場合も同じ。

## 実行ファイルを生成する

```sh
xbn build examples/hello.xbn -o ./hello
./hello
```

[最小サンプル](../examples/hello.xbn)の出力は `30` です。`-o` を省くと、入力と同じディレクトリに保存します。既定のファイル名は Linux と macOS では `hello`、Windows では `hello.exe` です。

## オブジェクトファイルを生成する

`xbn build --emit=obj` は、Linux GNU では ELF、macOS では Mach-O、Windows x86-64 では COFF のオブジェクトファイルを生成します。`-o` を省くと、入力の拡張子を `.o` に変えた名前で保存します。Windows の既定の拡張子は `.obj` です。

```sh
xbn build --emit=obj examples/hello.xbn -o ./hello.o
```

[外部リンカを使う手順](BUILD.md#外部リンカでリンクする)も参照できます。

## ソースコードを検査・整形する

```sh
xbn check examples/hello.xbn
xbn fmt examples/hello.xbn
```

`check` は `func main()` を持つファイルと、そのファイルの依存先を検査します。成功時は何も表示せず、失敗時は最初の診断を標準エラーに表示して終了コード `1` を返します。

`fmt` は指定ファイルをスペース4文字でインデントし、上書きします。入力と整形後の出力は、それぞれ1 MiBまでです。構文エラーがある場合は位置を表示し、ファイルを変更せずに終了します。

### 診断の読み方

`check`、`build`、`run`、`test`、`fmt` で共通するコンパイルエラーは、同じ形式で表示します。最初の行は `ファイル:行:列: エラー: 説明` です。続いて該当するソース行と、問題の範囲を示す `^` を表示します。上限超過の場合は、種類と位置を示し、ソースの抜粋や下線を表示しません。[上限と数え方](SYNTAX-TESTING.md#上限の数え方)を参照してください。修正の手掛かりがある場合は `ヒント:` を付けます。読み込んだモジュールでエラーが起きた場合は、そのモジュールのファイルと位置を示します。

行と列は1始まりです。列は Unicode の文字数で数え、タブも1文字として扱います。ソース表示ではタブを4桁ごとの空白に展開し、日本語などの表示幅に合わせて `^` を配置します。範囲が複数行に及ぶ場合は最初の行を示し、後続行にも続くことを添えます。ファイル末尾のエラーにも `^` を表示します。

次のソースで代入する値がない場合、`=` の直後を示します。

```basic
func main()
    let value: int =
endfunc
```

```text
sample.xbn:2:21: エラー: `=` の後に代入する値がありません
  2 |     let value: int =
    |                     ^
ヒント: 代入記号の後に、数値、文字列、変数名などの値を表す式を書いてください
```

`let value: str = 1` のように型が違う場合は、変数名と必要な型、実際の型を示します。引数の型が違う場合は関数名と引数番号、戻り値では `戻り値` を添えます。

```text
sample.xbn:2:22: エラー: 変数 `value` の初期値: 型が一致しません。必要な型は `str`、実際の型は `int` です
  2 |     let value: str = 1
    |                      ^
ヒント: 文字列リテラルは二重引用符で囲んでください。値を文字列に変換する場合は `str(...)` を使ってください
```

閉じ括弧や終了キーワードの不足では、必要な記号と実際の入力に加え、対応する `開始位置:` も表示します。複数の候補のどれにも型が一致しない場合は、候補ごとの不一致をヒントに示します。修正方法が一つに決まらない場合は、つづりや宣言、引数の型など、確認すべき点を案内します。

## ソースをその場で実行する

```sh
xbn run examples/hello.xbn
```

ファイル名の後に渡した引数は `env.args()` で取得できます。配布版では、`run` と `test` は通常、内蔵リンカとランタイムを使います。[ビルド手順](BUILD.md#開発用ビルド)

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
