# XBN for Visual Studio Code

`.xbn` ファイルを色分けする VS Code 拡張です。VS Code 1.85 以降で使えます。

## 対応機能

- 宣言、制御構文、組み込み型、組み込み関数、例外型の色分け
- 十進数、指数表記、演算子の色分け
- 通常文字列、補間文字列、複数行文字列、バイト列の色分け
- 補間内の式、入れ子の波括弧、書式指定の色分け
- 行コメントとブロックコメントの切り替え
- 括弧の対応表示と自動補完

色は選択中のテーマに従います。名前解決や型検査に基づく色分け、入力候補の補完、診断、整形は提供しません。構文と型の検査には `xbn check`、整形には `xbn fmt` を使ってください。

## インストール

ビルドには Node.js 22 以降と npm が必要です。リポジトリのルートから次を実行すると、インストール用の VSIX ファイルを生成できます。

```sh
cd tools/vscode-xbn
npm ci
npm test
npm run package
```

VS Code のコマンドパレットで `Extensions: Install from VSIX...` を選び、生成された `xbn-0.1.0.vsix` を指定してください。`code` コマンドが使える環境では、次でもインストールできます。

```sh
code --install-extension xbn-0.1.0.vsix
```

`.xbn` ファイルを開き、右下の言語モードが `XBN` になれば認識されています。別の言語になっている場合は、言語モードから `XBN` を選んでください。

## 開発・検証

`tools/vscode-xbn` を VS Code でフォルダーとして開き、F5 キーで拡張の開発用ウィンドウを起動します。リポジトリの `examples/hello.xbn` を開くと、色分けを確認できます。コマンドパレットの `Developer: Inspect Editor Tokens and Scopes` で、カーソル位置の色分けの分類を確認できます。

`npm test` は、VS Code が使う TextMate と Oniguruma で構文定義を検査します。予約語は字句解析器と照合し、文字列、コメント、補間、実際のサンプルとスモークテストの入力を検証します。拡張の実行時に npm の依存パッケージや XBN コンパイラは不要です。

構文定義は [xbn.tmLanguage.json](syntaxes/xbn.tmLanguage.json)、編集設定は [language-configuration.json](language-configuration.json) にあります。変更時は、次の仕様と実装を確認してください。

- [言語仕様](../../docs/XBN-LANGUAGE-SPEC.md)
- [字句解析器](../../crates/syntax/src/lexer.rs)
- [構文解析器](../../crates/syntax/src/parser.rs)
- [組み込み関数](../../crates/semantic/src/standard.rs)
- [コレクションの組み込み関数](../../crates/semantic/src/collections.rs)
- [標準モジュールの共有定義](../../crates/abi/src/standard.rs)
- [VS Code の構文ハイライトガイド](https://code.visualstudio.com/api/language-extensions/syntax-highlight-guide)

保守は XBN リポジトリで行います。不具合や改善の提案は、[GitHub の課題一覧](https://github.com/kyohx/xbn/issues)へ送ってください。
