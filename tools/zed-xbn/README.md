# XBN for Zed

`.xbn` ファイルを色分けする Zed 拡張です。色は選択中のテーマに従います。

## 対応機能

- 宣言、制御構文、型、関数、十進数、指数表記、演算子の色分け
- 通常文字列、補間文字列、複数行文字列、バイト列の色分け
- 補間内の式、入れ子の波括弧、書式指定の色分け
- 行コメントとブロックコメントの切り替え
- 括弧の対応表示と自動補完

色分けには Tree-sitter という構文解析ライブラリを使います。この文法は色分け用で、文の区切りや型の正当性は検査しません。診断には `xbn check`、整形には `xbn fmt` を使ってください。言語サーバーによる補完や整形は提供しません。

## インストール

Zed と Git を用意し、このリポジトリを取得してください。文法のビルドに必要な WASI SDK は、初回のインストール時に Zed がダウンロードします。ネットワーク接続が必要です。

1. Zed のコマンドパレットで `zed: extensions` を開きます。
2. `Install Dev Extension` を押し、このリポジトリの `tools/zed-xbn` を選びます。
3. `examples/hello.xbn` を開き、言語モードが `XBN` になっていることを確認します。

言語が認識されない場合は、言語モードから `XBN` を選んでください。インストールが失敗した場合は、`zed: open log` で詳細を確認できます。拡張を使う間はリポジトリのフォルダーを残してください。

## 開発・検証

開発には Node.js 22 以降と npm が必要です。リポジトリのルートから次を実行します。初回は Tree-sitter CLI と WebAssembly のビルド用ツールをダウンロードするため、ネットワーク接続が必要です。

```sh
cd tools/zed-xbn
npm ci
npm run generate
npm run build
npm test
```

テストは WebAssembly のパーサーで色分けと括弧対応のクエリを実行します。予約語は字句解析器と照合し、既存サンプルとスモークテストの入力も解析します。生成した `src/` のファイルは、Zed が文法をビルドできるようにコミットします。

文法を変更した場合は、生成・ビルドしてコミットし、[extension.toml](extension.toml) の `grammars.xbn.rev` をそのコミットの SHA に更新してから `npm test` を実行します。テストでは、指定したコミットと手元のパーサーが一致することも確認します。

ローカルで試す場合は `npm run dev` を実行し、Zed の `Install Dev Extension` で表示された `.dev` フォルダーを選んでください。ローカルのリポジトリとコミットを参照するため、文法の取得に GitHub への push は不要です。

通常のインストールでは、`rev` が指定するコミットを GitHub から取得します。配布前に、そのコミットを push してください。色分けクエリや編集設定だけの変更では、`rev` の更新は不要です。

文法は [grammar.js](tree-sitter-xbn/grammar.js)、色分けと編集設定は [languages/xbn](languages/xbn) にあります。変更時は次の仕様と実装を確認してください。

- [言語仕様](../../docs/XBN-LANGUAGE-SPEC.md)
- [字句解析器](../../crates/syntax/src/lexer.rs)
- [構文解析器](../../crates/syntax/src/parser.rs)
- [組み込み関数](../../crates/semantic/src/standard.rs)
- [コレクションの組み込み関数](../../crates/semantic/src/collections.rs)
- [Zed の言語拡張ガイド](https://zed.dev/docs/extensions/languages)
- [Zed の拡張開発ガイド](https://zed.dev/docs/extensions/developing-extensions)

保守は XBN リポジトリで行います。不具合や改善の提案は、[GitHub の課題一覧](https://github.com/kyohx/xbn/issues)へ送ってください。
