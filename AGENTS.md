# AGENTS.md

XBN は、X-BASIC を参考にした静的型付け言語です。このリポジトリは Rust 製のコンパイラ `xbn` とランタイムを含みます。コンパイラは `.xbn` ソースを Cranelift でネイティブコードに変換します。[README](README.md)

## 実装の入口

CLI の処理は [`crates/xbn/src/main.rs`](crates/xbn/src/main.rs) からたどれます。ローカルモジュールの読み込みは [`project.rs`](crates/xbn/src/project.rs)、実行ファイルのリンクは [`native.rs`](crates/xbn/src/native.rs) を確認してください。

| ディレクトリ | 役割 |
| --- | --- |
| [`crates/syntax`](crates/syntax) | 字句・構文解析で構文木（AST）を作る |
| [`crates/semantic`](crates/semantic) | 名前解決・型検査を行い、型付きの中間表現（HIR）を作る |
| [`crates/middle`](crates/middle) | HIR を制御フローと後始末を明示した中間表現（MIR）に変換する |
| [`crates/backend`](crates/backend) | MIR から Cranelift でオブジェクトファイルを生成する |
| [`crates/runtime`](crates/runtime) | 実行ファイルにリンクするランタイムを実装する |
| [`crates/abi`](crates/abi) | コンパイラとランタイムが共有する定義を持つ |

HIR の型は [hir.rs](crates/semantic/src/hir.rs)、文の意味解析は [analyze.rs](crates/semantic/src/analyze.rs) を確認してください。MIR の型は [mir.rs](crates/middle/src/mir.rs)、文の変換は [lower.rs](crates/middle/src/lower.rs)、制御フローの走査は [control_flow.rs](crates/middle/src/control_flow.rs) を確認してください。

意味解析の入口は [semantic/src/project.rs](crates/semantic/src/project.rs) です。宣言の登録は [declarations.rs](crates/semantic/src/project/declarations.rs)、登録した名前・型・メソッドの検索は [resolve.rs](crates/semantic/src/project/resolve.rs) を確認してください。関数本体と既定引数の解析は [functions.rs](crates/semantic/src/project/functions.rs)、ジェネリック関数の具体化と生成待ち関数の処理は [specialization.rs](crates/semantic/src/project/specialization.rs) が担当します。

ランタイムの値表現は [managed.rs](crates/runtime/src/managed.rs)、所有参照は [ownership.rs](crates/runtime/src/managed/ownership.rs)、循環参照の回収は [gc.rs](crates/runtime/src/managed/gc.rs) が担当します。生成コードの操作番号は [dispatch.rs](crates/runtime/src/managed/dispatch.rs) で振り分けます。配列・辞書・集合の実装は [collections.rs](crates/runtime/src/managed/collections.rs) からたどれます。

構文を変えるときは [`formatter.rs`](crates/syntax/src/formatter.rs) への影響も確認してください。標準モジュールの関数を変えるときは、[共有シグネチャ](crates/abi/src/standard.rs)と[ランタイムの実装](crates/runtime/src/managed/standard)を照合してください。

Rust 製外部ライブラリの開発者向け SDK とパッカーは [tools/xbn-sdk](tools/xbn-sdk) にあります。

## 仕様の参照先

- XBN のコードを書く前に、[XBNでつまずきやすい点](docs/XBN-PITFALLS.md)を読んでください。
- 構文、型、評価順序は [言語仕様](docs/XBN-LANGUAGE-SPEC.md)を参照してください。
- 標準関数は [標準ライブラリ仕様](docs/XBN-STANDARD-LIBRARY.md)、例外型と発生条件は [例外リファレンス](docs/XBN-EXCEPTION-REFERENCE.md)を参照してください。
- CLI の引数と動作は [CLI ガイド](docs/CLI.md)を参照してください。
- 内部 ABI や参照カウントの設計は [v0.1 の実装設計書](docs/XBN-DESIGN-0-1.md)を参照してください。[v0.2 の機能設計案](docs/XBN-DESIGN-0-2.md)は将来の変更案です。

### MCP とローカルツールの使い分け

- XBN のAPI名や機能名が分かっている場合、[XBN MCP](tools/xbn-mcp/README.md) の `search_reference` で現行仕様を、`search_examples` でサンプルを調べる。返される版と参照先を確認する。
- 実装コード、広い範囲の探索、検索語が不明な場合やMCPで十分な結果が得られない場合は、`rg` とファイルの直接参照を使う。抜粋だけでは不足する場合は参照先を読む。
- シェルで検査できる場合は `xbn check` を直接実行する。シェルを使えない場合や構造化診断が必要な場合はMCPの `check` を使う。
- 同じ調査を両方で繰り返さない。文書とコンパイラの版が異なる場合は、対象チェックアウトの実装と仕様を確認する。

## 開発と検証

開発環境は macOS を前提とします。以下のコマンドはリポジトリのルートで実行します。Rust のバージョンは [`rust-toolchain.toml`](rust-toolchain.toml) で固定しています。

```sh
cargo test --workspace --locked
cargo run --locked -p xbn -- check examples/hello.xbn
sh tests/smoke.sh
```

`check` は構文と型を検査し、成功時は何も出力しません。スモークテストの入力は [`tests/fixtures/smoke`](tests/fixtures/smoke)、期待する出力や診断は [`tests/`](tests) のスクリプトを参照してください。

- Linux ARM64 向けの検証は `docker compose run --rm -T test` を使います。x86-64 向けはコマンドの先頭に `XBN_TEST_ARCH=amd64` を付けます。
- PR の自動検証は Linux で実行します。`main` へのマージ後は [Linux CI](.github/workflows/ci.yml)、[macOS CI](.github/workflows/macos.yml)、[Windows CI](.github/workflows/windows.yml) の対象ジョブを確認してください。
- macOS と Windows の `main` 自動検証に個別承認は不要です。追加の手動実行・再実行には、費用がかかるため事前承認を得てください。起動条件と確認手順は [テストと CI](docs/TEST-CI.md#ci-の起動と結果確認)を参照してください。

開発版の `run` と `test` を使うときは、`xbn` と `xb-runtime` をビルドします。外部リンカの要件と配布版の作り方は [ビルド手順](docs/BUILD.md)を参照してください。
