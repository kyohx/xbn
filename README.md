# XBN - a programming language

[![Linux CI](https://github.com/kyohx/xbn/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kyohx/xbn/actions/workflows/ci.yml)
[![macOS CI](https://github.com/kyohx/xbn/actions/workflows/macos.yml/badge.svg?branch=main)](https://github.com/kyohx/xbn/actions/workflows/macos.yml)
[![Windows CI](https://github.com/kyohx/xbn/actions/workflows/windows.yml/badge.svg?branch=main)](https://github.com/kyohx/xbn/actions/workflows/windows.yml)
[![Version](https://img.shields.io/github/v/release/kyohx/xbn?label=version&color=2563eb)](https://github.com/kyohx/xbn/releases/latest)

XBN は、[X-BASIC](https://ja.wikipedia.org/wiki/X-BASIC) からインスパイアされた、プログラミング初心者向けの静的型付けのコンパイル型プログラミング言語です。
他のプログラミング言語からも様々な機能を取り入れていて、 XBN を一言で表現するなら、Pythonの手軽さ、TypeScriptの型安全性、Goの開発体験を備えたモダンBASIC になります。

**現在は `v0.2` のベータ版です。** 正式版に向けて、言語仕様や標準ライブラリ、CLI は変更されることがあります。

**重要:** このソフトウェアは「無保証」です。[免責事項](README.md#免責事項)を承諾した方のみ使用できます。

## 対応環境

以下のOS/CPUに公式対応します。

- Linux
  - ARM64
  - x86-64
- macOS
  - ARM64 (Apple silicon)
- Windows
  - x86-64

`xbn` コンパイラは実行している OS と CPU 向けのプログラムを生成します。

## インストール方法

Linux版の`xbn`コンパイラは [Releaseページ](https://github.com/kyohx/xbn/releases)にてダウンロード可能です。

macOS, Windows 版については、ローカル環境にてこのリポジトリをclone後、[ビルド](docs/BUILD.md)を行って下さい。

## コード例

実行は `func main()` から始まります。次の例では、入力された数値を3倍して表示します。

```basic
func triple(text: str) -> int
    let value = int(text)
    return value * 3
endfunc

func main()
    try
        let number = input("数を入力してください:")
        let value = triple(number)
        print(f"{number} * 3 = {value}")
    catch ValueError
        print("入力した値が不正です")
    finally
        print("処理を終了しました")
    endtry
endfunc
```

## CLI(コンパイラ) の使い方

詳細は [CLI ガイド](docs/CLI.md) を参照してください。

- `xbn build` はソースから実行ファイルを生成します。
- `xbn check` はソースと依存先の構文・型を検査します。
- `xbn fmt` はソースを整形して上書きします。
- `xbn run` はソースをコンパイルしてその場で実行します。
- `xbn test` は `test_*.xbn` からテストを見つけて実行します。
- `xbn --help` はコマンド一覧と引数を表示します。
- `xbn --version` はコンパイラのバージョンを表示します。

コンパイルエラー時には、ソース行と問題の範囲を表示します。表示例は [CLI ガイド](docs/CLI.md#診断の読み方)を参照してください。

## ドキュメント

#### 仕様
- [言語仕様](docs/XBN-LANGUAGE-SPEC.md)
- [組み込み関数・標準ライブラリ仕様](docs/XBN-STANDARD-LIBRARY.md)

#### リファレンス
- [組み込み関数・標準ライブラリ リファレンス](docs/XBN-LIBRARY-REFERENCE.md)
- [標準例外リファレンス](docs/XBN-EXCEPTION-REFERENCE.md)
- [スレッドセーフ性リファレンス](docs/XBN-THREAD-SAFETY-REFERENCE.md)

#### 外部ライブラリ
- [Rust SDK チュートリアル](crates/library-sdk/README.md#チュートリアル)
- [XBN 開発支援 MCP サーバー](tools/xbn-mcp/README.md)

#### XBNサンプルソースコード
- [サンプル一覧と実行方法](examples/README.md)

#### 構文ハイライト
- [VS Code 向けの構文ハイライト](tools/vscode-xbn/README.md)
- [Zed 向けの構文ハイライト](tools/zed-xbn/README.md)
- [Vim 向けの構文ハイライト](tools/vim-xbn/README.md)

#### 設計書
- [処理系実装設計書 v0.1](docs/XBN-DESIGN-0-1.md)
- [v0.2 の設計案](docs/XBN-DESIGN-0-2.md)
- [v0.3 の設計案](docs/XBN-DESIGN-0-3.md)

#### その他
- [XBNでつまずきやすい点](docs/XBN-PITFALLS.md)
- [構文処理の上限と検証](docs/SYNTAX-TESTING.md)

## ベータ版の制限

- **パッケージ管理**は未実装です。
- **言語機能**: 各スレッド内の実行は同期的です。スレッド間の共有メモリと強制停止、非同期処理、FFI、ラムダ式・クロージャ、ユーザー定義の例外型は未実装です。
- **グラフィックスと音声**: グラフィックス, サウンドのモジュールは未実装です。

## 免責事項

本ソフトウェアは「現状のまま」提供され、明示または黙示を問わず、いかなる保証も行いません。これには、動作の正確性、バグがないこと、および利用者の特定の目的に対して役立つこと（特定目的への適合性）の保証が含まれますが、これらに限定されません。
本ソフトウェアの使用または使用不能から生じるいかなる損害についても、開発者(kyohx)は一切の責任を負いません。
