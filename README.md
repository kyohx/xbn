# XBN - a programming language

XBN は、[X-BASIC](https://ja.wikipedia.org/wiki/X-BASIC) の文法をモチーフにした、静的型付けのコンパイル型プログラミング言語です。`if ... endif` や `for ... next` でブロックを記述し、ネイティブコードにコンパイルします。Python のように、実行時のエラーを型ごとに捕捉し、`finally` で後処理できます。

**現在は `v0.1` のベータ版です。** 正式版に向けて、言語仕様や標準ライブラリ、CLI は変更されることがあります。

## ドキュメント

#### 仕様
- [言語仕様](docs/XBN-LANGUAGE-SPEC.md)
- [組み込み関数・標準ライブラリ仕様](docs/XBN-STANDARD-LIBRARY.md)

#### リファレンス
- [組み込み関数・標準ライブラリ リファレンス](docs/XBN-LIBRARY-REFERENCE.md)
- [標準例外リファレンス](docs/XBN-EXCEPTION-REFERENCE.md)

#### XBNサンプルソースコード
- [サンプル一覧と実行方法](examples/README.md)

#### 構文ハイライト
- [VS Code 向けの構文ハイライト](tools/vscode-xbn/README.md)
- [Zed 向けの構文ハイライト](tools/zed-xbn/README.md)
- [Vim 向けの構文ハイライト](tools/vim-xbn/README.md)

#### 設計書
- [処理系実装設計書 v0.1](docs/XBN-DESIGN-0-1.md)
- [v0.2 の設計案](docs/XBN-DESIGN-0-2.md)

#### その他
- [XBNでつまずきやすい点](docs/XBN-PITFALLS.md)

## CLI の使い方

コマンド例とオプションは [CLI ガイド](docs/CLI.md)、コンパイラの用意と PATH の設定は [ビルド手順](docs/BUILD.md)を参照してください。

- `xbn build` はソースから実行ファイルを生成します。
- `xbn check` はソースと依存先の構文・型を検査します。
- `xbn fmt` はソースを整形して上書きします。
- `xbn run` はソースをコンパイルしてその場で実行します。
- `xbn test` は `test_*.xbn` からテストを見つけて実行します。
- `xbn --help` はコマンド一覧と引数を表示します。
- `xbn --version` はコンパイラのバージョンを表示します。

コンパイルエラーには、ソース行と問題の範囲を表示します。入力上限の超過では、種類とソース位置を表示します。型の不一致では必要な型と実際の型を示し、修正の手掛かりを添えます。表示例は [CLI ガイド](docs/CLI.md#診断の読み方)を参照してください。

## コード例

実行は `func main()` から始まります。次の例では、負の件数を `ValueError` として送出し、呼び出し元で捕捉します。

```basic
func parse_count(text: str) -> int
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

入力上限と開発者向けの検証手順は[構文処理の上限と検証](docs/SYNTAX-TESTING.md)を参照してください。

## 言語仕様の概要

| 項目 | 概要 |
| --- | --- |
| 構文 | ソースファイルの拡張子は `.xbn`。文は原則として改行で区切ります。 |
| 型と宣言 | `let` で変数、`const` でコンパイル時定数を宣言します。型注釈と型推論を使えます。 |
| 基本型 | `int`、`float`、`bool`、`byte`、`str`、`bytes` を使えます。 |
| データ構造 | 配列、辞書、集合、構造体、列挙型、`T?` で表す Optional 型を使えます。 |
| 関数 | 関数値、オーバーロード、デフォルト引数、ジェネリック関数を扱えます。 |
| ストリーム | `yield` で値を1つずつ生成し、`for ... in` で取り出せます。 |
| モジュール | 標準は `import 名前`、ローカルは `import .名前` で読み込みます。 |
| 例外 | `throw` で送出し、`try ... catch ... finally ... endtry` で処理します。 |
| 未捕捉例外 | 診断には発生位置と呼び出し履歴が含まれます。 |
| 浅いコピー | `copy()` で配列・辞書・集合・バイト列をコピーできます。内部の参照先は共有します。 |
| 標準ライブラリ | ファイル操作、JSON、正規表現、日時、HTTP/HTTPS、TCP/UDP、テスト用アサーションなどを提供します。 |

## ベータ版の制限

- **対象環境**: GNU/Linux は ARM64 と x86-64、macOS は ARM64、Windows は x86-64 に対応します。`xbn` は実行している OS と CPU 向けのプログラムを生成します。
- **パッケージ管理**は未実装です。
- **言語機能**: 実行は同期・単一スレッドです。非同期処理、FFI、ラムダ式・クロージャ、ユーザー定義の例外型は未実装です。
- **メモリ管理**: 参照カウントを使います。循環参照の自動回収は未実装です。
- **グラフィックスと音声**: 描画、スプライト、サウンドのモジュールは未実装です。
