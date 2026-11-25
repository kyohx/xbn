# XBN - a programming language

XBN は、[X-BASIC](https://ja.wikipedia.org/wiki/X-BASIC) の文法をモチーフにした、静的型付けのコンパイル型プログラミング言語です。`if ... endif` や `for ... next` でブロックを記述し、ネイティブコードにコンパイルします。Python のように、実行時のエラーを型ごとに捕捉し、`finally` で後処理できます。

**現在は v0.1.21 のベータ版です。** 正式版に向けて、言語仕様や標準ライブラリ、CLI は変更されることがあります。

## CLI の使い方

コマンド例とオプションは [CLI ガイド](docs/CLI.md)、コンパイラの用意と PATH の設定は [ビルド手順](docs/BUILD.md)を参照してください。

- `xbn build` はソースから実行ファイルを生成します。
- `xbn check` はソースと依存先の構文・型を検査します。
- `xbn fmt` はソースを整形して上書きします。
- `xbn run` はソースをコンパイルしてその場で実行します。
- `xbn test` は `test_*.xbn` からテストを見つけて実行します。
- `xbn --help` はコマンド一覧と引数を表示します。
- `xbn --version` はコンパイラのバージョンを表示します。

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

## ベータ版の制限

- **対象環境**: 対応 OS は GNU/Linux と macOS です。CPU は `xbn` をビルドした環境の ARM64 または x86-64 です。Windows 向けの実行ファイル生成と、`xbn` からのクロスコンパイルは未対応です。
- **パッケージ管理**は未実装です。
- **言語機能**: 実行は同期・単一スレッドです。非同期処理、FFI、ラムダ式・クロージャ、ユーザー定義の例外型は未実装です。
- **メモリ管理**: 参照カウントを使います。循環参照の自動回収は未実装です。
- **グラフィックスと音声**: 描画、スプライト、サウンドのモジュールは未実装です。

## ドキュメントとサンプル

- [言語仕様](docs/XBN-LANGUAGE-SPEC.md) · [標準例外リファレンス](docs/XBN-EXCEPTION-REFERENCE.md)
- [標準ライブラリ仕様](docs/XBN-STANDARD-LIBRARY.md) · [関数リファレンス](docs/XBN-LIBRARY-REFERENCE.md)
- [処理系実装設計書](docs/XBN-DESIGN-0-1.md) · [v0.2.0 の設計案](docs/XBN-DESIGN-0-2.md)

### サンプルの実行

- [整数の足し算](examples/hello.xbn)は、10と20を足す最小例です。`xbn run examples/hello.xbn` は `30` と表示します。
- [挿入ソート](examples/insertion-sort.xbn)は、負数や重複を含む整数の配列を昇順に並べ替えます。`xbn run examples/insertion-sort.xbn` で結果を表示します。
- [気象庁の天気予報 CLI](examples/weather.xbn)は、指定した地域の天気予報を取得します。`xbn run examples/weather.xbn -- 130000` は東京都の例です。
- [ハイ＆ロー](examples/high-low.xbn)は、上か下かのヒントを頼りに、1〜100の隠された数字を当てます。`xbn run examples/high-low.xbn` で遊べます。
- [フィボナッチ数](examples/fibonacci.xbn)は再帰で計算します。`xbn run examples/fibonacci.xbn -- 10` は `F(10) = 55` と表示します。
- [チンチロリン](examples/chinchirorin.xbn)は、サイコロ3個で役を作ってコンピューターと対戦します。`xbn run examples/chinchirorin.xbn` で遊べます。
- [TCP チャット](examples/tcp-chat.xbn)は、同じ PC の端末2つで交互にメッセージを送れます。

チャットは片方の端末で `xbn run examples/tcp-chat.xbn -- listen` を実行します。
接続待ちの表示が出たら、もう片方で `xbn run examples/tcp-chat.xbn -- connect` を実行します。
接続側から送信し、`/quit` で終了します。既定のポートは `8765` です。
ポートを変更する場合は両方のコマンドの末尾に同じ番号を指定します。
