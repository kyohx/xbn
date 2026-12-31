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

## 構造体を返す

座標を返す関数なら、`api.xbn` に座標の型と関数を宣言します。構造体を公開するには `pub struct` と書き、フィールドには `pub` を付けません。

```xbn
pub struct Point
    x: float
    y: float
endstruct

pub func origin() -> Point
endfunc
```

SDK が Rust の型 `xbn_types::Point` を生成します。`src/lib.rs` では、自分で同名の型を定義せず、生成された型の全フィールドに値を入れて返します。

```rust
fn origin() -> Result<xbn_types::Point, Error> {
    Ok(xbn_types::Point { x: 0.0, y: 0.0 })
}
```

利用側は通常の XBN 構造体としてフィールドを読み書きできます。

```xbn
import words

func main()
    let p: words.Point = words.origin()
    p.x = 3.0
    print(p.x)
endfunc
```

[`words.sample(i: int) -> Sample` の宣言](../../tests/fixtures/library-sdk/words/api.xbn)は、入れ子の構造体の例です。[Rust 実装](../../tests/fixtures/library-sdk/words/src/lib.rs)は `xbn_types::Sample` に `xbn_types::Point`、文字列、バイト列などを入れて返します。

XBN の型名・フィールド名が Rust のキーワードなら、Rust 側では `r#type` のように書きます。`_`、`crate`、`self`、`Self`、`super` は例外で、SDK が `__xbn_` を前に付けます。名前が重ならないよう、もともと `__xbn_` で始まる名前にも同じ接頭辞を付けます。たとえば XBN の `crate` は Rust では `__xbn_crate` です。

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
| 公開構造体（戻り値のみ） | `xbn_types::構造体名` |

- 引数の文字列とバイト列は Rust 側にコピーします。Rust の値を変更・保持しても呼び出し元には影響しません。
- 戻り値の文字列とバイト列は、実行ファイルが持つ XBN ランタイムで新しく確保します。ライブラリに XBN ランタイムをリンクしたり、XBN の内部ポインターを保持したりしません。
- 構造体を返すたびに、ランタイムが全フィールドをコピーして新しい XBN 構造体を作ります。入れ子の文字列やバイト列も Rust の値とは独立し、別の呼び出しの戻り値とも共有しません。失敗時は作成途中の値を解放し、呼び出し側には返しません。
- 受け取った後は [XBN の代入規則](../../docs/XBN-LANGUAGE-SPEC.md#構造体)に従います。例えば `b = a` は構造体をコピーしますが、`bytes` フィールドの参照先は共有します。
- `Err(Error::value(...))` は XBN の `ValueError`、`Err(Error::new(...))` は `Error` になります。Rust の panic は呼び出し境界で捕捉し、XBN の `Error` に変換します。Rust の既定の panic フックは標準エラーに出力することがあります。プロセスの強制終了やメモリ不足は捕捉できません。
- `Bindings::initialize` と `finalize` で、引数なしの初期化・終了関数を指定できます。初期化を始めたモジュールは、初期化の途中で失敗しても後始末の対象です。終了関数は取得済みの資源だけを解放してください。初期化していないモジュールの終了関数は呼びません。
- 終了関数は初期化と逆の順に呼びます。終了関数に失敗しても残りの後始末は続けます。初期化・本体の例外や終了コードを優先し、それらがなければ最初に失敗した終了関数の例外を返します。
- `thread_safe` は既定で偽です。実装と依存先の同時呼び出しが安全と確認できた関数だけ、`.thread_safe("関数名")` で宣言します。この指定は関数にロックを追加しません。

## 制約

以下は Rust SDK の制約です。XBN 製ライブラリの構造体には適用しません。

- 構造体は関数の引数にできません。
- フィールドに使えるのは `int`、`float`、`bool`、`byte`、`str`、`bytes` と、同じ `api.xbn` に宣言した同じ条件の公開構造体です。配列や Optional、ファイルなどのハンドルは渡せません。
- 非公開フィールド、フィールドの既定値、コンストラクター、メソッド、インターフェースの実装、ジェネリック構造体は宣言できません。
- 公開関数ではオーバーロード、既定引数、ジェネリック、関数値を使えません。
- Rust の既定のリリースプロファイルを使います。`panic=abort` は使用できません。フル LTO や独自のグローバルアロケーターを使うライブラリは対象外です。
