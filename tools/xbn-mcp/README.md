# XBN 開発支援 MCP サーバー

XBN の現行仕様とサンプルを AI から参照し、作成したコードを `xbn check` で検査するローカルツールです。[公式 Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk)（rmcp）を使います。コンパイラとは独立した Cargo プロジェクトです。

## ビルド

XBN リポジトリを取得し、[コンパイラをビルド](../../docs/BUILD.md)してください。同じチェックアウトから MCP サーバーをビルドします。

```sh
cargo build --locked --release --manifest-path tools/xbn-mcp/Cargo.toml
```

実行ファイルは `tools/xbn-mcp/target/release/xbn-mcp` に生成されます。Rust のバージョンはリポジトリと共通です。

## Codex から使う

次の例を `~/.codex/config.toml` に追加します。各パスは実際の絶対パスに置き換えてください。サーバーは Codex が起動します。常駐プロセスの起動やポートの開放は不要です。

```toml
[mcp_servers.xbn]
command = "/path/to/xbn/tools/xbn-mcp/target/release/xbn-mcp"
args = [
    "--repo", "/path/to/xbn",
    "--project-root", "/path/to/my-project",
    "--xbn", "/path/to/xbn-binary",
]
```

- `--repo`: 仕様書とサンプルを検索する XBN リポジトリ。
- `--project-root`: 検査を許可するプロジェクトのディレクトリ。依存ライブラリもこの範囲内に置きます。
- `--xbn`: 信頼できる XBN コンパイラの実行ファイル。
- `--timeout-seconds`: 検査の時間制限。省略時は10秒、指定範囲は1〜60秒。

Codex を再起動して `codex mcp list` または `/mcp` で登録を確認します。[Codex の設定リファレンス](https://developers.openai.com/docs/config-file/config-reference)も参照してください。

AI に次のように指示すると、仕様の確認から検査まで進められます。

> XBN の thread.spawn の仕様とサンプルを調べて、二つの計算を並行実行する main.xbn を作成して。作成後は XBN MCP の check で構文と型を検査して。

## AI向けの使い分け

サーバーはMCPの接続情報に使い分けの説明を含めます。XBNリポジトリの [AGENTS.md](../../AGENTS.md#mcp-とローカルツールの使い分け) にも同じ方針を記載します。

- API名や機能名が分かる仕様・サンプル検索はMCPを優先します。
- 広い範囲の調査、実装コードの確認、MCPの検索結果が不十分な場合は `rg` と直接参照を使います。
- シェルで検査できる場合は `xbn check` を直接使います。シェルを使えない場合や構造化診断が必要な場合はMCPを使います。
- 二重に調査せず、抜粋では足りない情報は参照先で確認します。

## ツール

| ツール | 引数 | 結果 |
| --- | --- | --- |
| `search_reference` | `query`, `limit`（省略可） | 現行仕様の該当箇所 |
| `search_examples` | `query`, `limit`（省略可） | 既存サンプルの該当箇所 |
| `check` | `path` | コンパイラの検査結果 |

### 仕様・サンプルを検索する

`query` は日本語または英語の検索語です。英字の大文字と小文字は区別しません。空白で区切った語をすべて含む箇所を検索します。

```json
{"query":"thread.spawn", "limit":3}
```

結果は `reference_version`、`results`、`total_matches` です。各検索結果にリポジトリからの相対パス、見出し、抜粋の開始行、抜粋を含めます。見つからない場合は空の配列を返します。

検索対象は言語仕様、標準ライブラリ仕様、ライブラリ・例外・スレッドセーフ性のリファレンス、つまずきやすい点、`examples/` 直下の XBN ソースです。未実装の設計案は検索しません。ファイルを呼び出しごとに読み込むため、文書更新後も再ビルドは不要です。

### ソースを検査する

```json
{"path":"src/main.xbn"}
```

`path` は許可したプロジェクトからの相対パス、または範囲内の絶対パスです。入力ファイルと同じディレクトリの XBN ソース、最寄りの `xbn.toml`、設定が指す外部ライブラリを読み取り、隔離した一時ディレクトリに複製します。そこで既存の `xbn check` を実行します。元のソースは変更しません。

結果は `success`、`compiler_version`、`reference_version`、`version_match`、`diagnostic`、`stdout` です。コンパイルエラー時は `success: false` とし、ファイル名・行・列・説明・ヒントを解析します。診断を解析できない場合も `diagnostic.raw` に元の出力を返します。許可範囲外、過大入力、タイムアウトなどはツールエラーです。

文書とコンパイラの版が異なる場合は `warning` に通知します。同じ版文字列でも、開発版同士のコミットは異なる場合があります。同じチェックアウトのコンパイラを指定してください。

## 制約

- stdio 接続のみ。HTTP サーバー、認証、外部サービスへの通信は提供しません。ただし MCP クライアントは返された結果を利用するため、公開してよいプロジェクトだけを許可してください。
- プログラムの実行、シェルコマンド、ソースの編集はできません。
- 許可範囲外のパス、シンボリックリンク、通常ファイル以外のソースや依存先は拒否します。設定内の全依存先が許可範囲内にある必要があります。許可範囲より上位の設定は使用しません。
- 検索語は512バイト、検索件数は最大10件、抜粋は2,400文字、MCP 入力は64 KiBを上限とします。
- 検査ディレクトリの項目は4,096件、ソースは1ファイル2 MiB、設定は1 MiB、依存先は128件、依存パスは4,096バイト、複製合計は128 MiBまでです。
- コンパイラの標準出力・標準エラーは各64 KiBを上限とします。時間切れと出力超過では子プロセスを終了して回収します。
- 同時に1件のツールを処理します。処理中の別リクエストには再試行を返します。
- ローカルの信頼できるコンパイラとプロジェクトを前提とします。OS レベルの不正プロセス隔離や、同時にファイルを書き換える別のローカルプロセスからの保護は目的としません。

## 検証

Python 3.11 以降を用意し、リポジトリのルートで実行します。テストは実コンパイラを起動し、MCP の新旧プロトコルから3ツールを呼び出します。AI サービスには接続しません。

```sh
cargo test --locked --manifest-path tools/xbn-mcp/Cargo.toml
python3 tools/xbn-mcp/tests/integration.py \
    --server tools/xbn-mcp/target/release/xbn-mcp \
    --repo . --xbn /path/to/xbn-binary
```

MCP 専用 CI は Linux ARM64・x86-64 で実行します。通常の XBN ビルドと配布物には MCP サーバーを含めません。
