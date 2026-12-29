# Rust 製 XBN ライブラリを配布する

SDK はライブラリ開発者向けです。利用者は `.xbn.lib` を登録するだけで、Rust や SDK を必要としません。以下は [words のサンプル](../../tests/fixtures/library-sdk/words)を使い、Mac で `words.xbn.lib` を作る手順です。

## 公開関数を定義する

`api.xbn` に公開関数の名前・引数・戻り値を書きます。関数本体は空にします。

```xbn
pub func decorate(value: str) -> str
endfunc
```

`build.rs` で宣言を読み込み、呼び出し用コードと `api.json` を生成します。`src/lib.rs` では、同じ名前の Rust 関数を実装します。

```rust
use xb_library_sdk::Error;
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

fn decorate(value: String) -> Result<String, Error> {
    Ok(format!("[{value}]"))
}
```

`Cargo.toml` は [サンプル](../../tests/fixtures/library-sdk/words/Cargo.toml)を参照してください。`crate-type` は `staticlib` です。通常の依存には `xb-library-sdk`、ビルド時の依存には `xb-library-sdk-publisher` を指定します。配布先の XBN と同じ版の SDK と、XBN の [固定 Rust ツールチェーン](../../rust-toolchain.toml)を使います。

## 配布ファイルを作る

XBN リポジトリのルートで実行してください。この例の対象は macOS ARM64 です。

```sh
export CARGO_TARGET_DIR="$PWD/target"
export XBN_SDK_METADATA_DIR="$PWD/target/words-api"
target=aarch64-apple-darwin
cargo build --release --target "$target" --manifest-path tests/fixtures/library-sdk/words/Cargo.toml
cargo run --locked -p xb-library-sdk-publisher --bin xbn-sdk-pack -- \
  words 0.1.0 "$XBN_SDK_METADATA_DIR/words.api.json" target/words.xbn.lib \
  "$target=$CARGO_TARGET_DIR/$target/release/libfixture_words.a"
```

複数の環境に対応するときは、対象ごとにビルドし、同じコマンドに `ターゲット=アーカイブ` を追加します。XBN の出力先を指定し、ビルドするマシンとは区別してください。SDK は、すべてのアーカイブの対象環境、公開シンボル、生成時の API 情報が一致するか検査します。生成済みの `api.json` は編集しません。macOS の追加のシステムシンボルを使う場合は、出力ファイルの直後に `--system-imports JSONファイル` を指定します。

配布ファイルは信頼できる経路で渡してください。API の照合は誤った組み合わせを検出するもので、配布元を認証しません。利用側のプロジェクトで `[dependencies]` に登録した後は、`import words` で呼び出せます。完成した実行ファイルに `.xbn.lib` の同梱は不要です。

## 値とエラーの扱い

| XBN | Rust |
|---|---|
| `int` | `i64` |
| `float` | `f64` |
| `bool` | `bool` |
| `byte` | `u8` |
| `str` | `String` |
| `bytes` | `Vec<u8>` |
| 戻り値なし | `()` |

- 引数の文字列とバイト列は Rust 側にコピーします。Rust の値を変更・保持しても呼び出し元には影響しません。
- 戻り値の文字列とバイト列は、実行ファイルが持つ XBN ランタイムで新しく確保します。ライブラリに XBN ランタイムをリンクしたり、XBN の内部ポインターを保持したりしません。
- `Err(Error::value(...))` は XBN の `ValueError`、`Err(Error::new(...))` は `Error` になります。Rust の panic は呼び出し境界で捕捉し、XBN の `Error` に変換します。Rust の既定の panic フックは標準エラーに出力することがあります。プロセスの強制終了やメモリ不足は捕捉できません。
- `Bindings::initialize` と `finalize` で、引数なしの初期化・終了関数を指定できます。初期化を始めたモジュールは、初期化の途中で失敗しても後始末の対象です。終了関数は取得済みの資源だけを解放してください。初期化していないモジュールの終了関数は呼びません。
- 終了関数は初期化と逆の順に呼びます。終了関数に失敗しても残りの後始末は続けます。初期化・本体の例外や終了コードを優先し、それらがなければ最初に失敗した終了関数の例外を返します。
- `thread_safe` は既定で偽です。実装と依存先の同時呼び出しが安全と確認できた関数だけ、`.thread_safe("関数名")` で宣言します。この指定は関数にロックを追加しません。
- Rust 製ライブラリでは、表の型を使う公開関数に対応します。構造体、オーバーロード、既定引数、ジェネリック、関数値は SDK の対象外です。XBN 製ライブラリとは区別してください。
- Rust の既定のリリースプロファイルを使います。`panic=abort` は使用できません。フル LTO や独自のグローバルアロケーターを使うライブラリは対象外です。
