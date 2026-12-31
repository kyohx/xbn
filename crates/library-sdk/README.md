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

## 複合値を受け渡す

配列、辞書、Optional を引数と戻り値に使えます。同じ `api.xbn` に宣言した公開構造体も引数にでき、フィールドにこれらの型を使えます。

例えば、一覧の先頭だけを取り出す関数を `api.xbn` に追加します。

```xbn
pub struct Request
    labels: str[]
    limit: int?
endstruct

pub func preview(request: Request) -> str[]
endfunc
```

Rust の関数は生成された構造体を受け取ります。件数は `Option<i64>` として受け取り、`None` なら全件を返します。

```rust
fn preview(mut request: xbn_types::Request) -> Result<Vec<String>, Error> {
    if let Some(limit) = request.limit {
        let count = usize::try_from(limit)
            .map_err(|_| Error::value("invalid limit"))?;
        request.labels.truncate(count);
    }
    Ok(request.labels)
}
```

この関数を words ライブラリに追加すると、利用側では次のように呼び出せます。Rust が配列を短くしても、XBN 側の元の配列は変わりません。

```xbn
import words

func main()
    let request = words.Request(["A", "B", "C"], 2)
    let result = words.preview(request)
    print(len(request.labels), len(result))
endfunc
```

出力は `3 2` です。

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
| `T[]` | `Vec<T>` |
| `T[,]`、`T[,,]` など | `xb_library_sdk::Array<T, N>` |
| `dict[K, V]` | `Vec<(K, V)>` |
| `T?` | `Option<T>` |
| 構造体 `S?` | `Option<Box<xbn_types::S>>` |
| 公開構造体 | `xbn_types::構造体名` |

`T`、`K`、`V` は対応する Rust 型に置き換えます。例えば `int[][]` は `Vec<Vec<i64>>`、`dict[str, int?]` は `Vec<(String, Option<i64>)>` です。

矩形配列の `N` は次元数です。`Array` の `shape: [usize; N]` には各次元の長さを、`elements: Vec<T>` には全要素を順に格納します。最後の次元の添字が最も速く変わります。例えば、2行3列の `int[,]` は次の Rust 値で表せます。

```rust
xb_library_sdk::Array {
    shape: [2, 3],
    elements: vec![1_i64, 2, 3, 4, 5, 6],
}
```

辞書のキーは `int`、`bool`、`byte`、`str` のいずれかです。Rust 側の組の順序を XBN の挿入順とします。重複キーを含む辞書や、次元の長さと要素数が一致しない矩形配列を返すと `ValueError` になります。

Optional の `null` は `None`、値があれば `Some(value)` です。`None` と空の配列・辞書・文字列・バイト列は区別します。構造体を直接包む Optional だけは `Option<Box<T>>` を使います。これにより再帰的な構造体も表現できます。

- 引数は Rust が所有する値にコピーします。Rust の値を変更・保持しても呼び出し元には影響しません。
- 文字列・バイト列・複合値の戻り値は XBN ランタイムで新しく確保します。全フィールドや要素の変換が成功した場合だけ公開します。途中で失敗した場合は確保済みの値を解放します。
- 同じ配列などを複数の場所から参照していても、境界を越えた後はそれぞれ独立した値になります。循環参照を含む引数は `ValueError` になります。受け取った後に配列などの参照を共有する [XBN の代入規則](../../docs/XBN-LANGUAGE-SPEC.md#構造体)は変更しません。
- ライブラリに XBN ランタイムをリンクしたり、XBN の内部ポインターを保持したりしません。
- `Err(Error::value(...))` は XBN の `ValueError`、`Err(Error::new(...))` は `Error` になります。Rust の panic は呼び出し境界で捕捉し、XBN の `Error` に変換します。Rust の既定の panic フックは標準エラーに出力することがあります。プロセスの強制終了やメモリ不足は捕捉できません。
- `Bindings::initialize` と `finalize` で、引数なしの初期化・終了関数を指定できます。初期化を始めたモジュールは、初期化の途中で失敗しても後始末の対象です。終了関数は取得済みの資源だけを解放してください。初期化していないモジュールの終了関数は呼びません。
- 終了関数は初期化と逆の順に呼びます。終了関数に失敗しても残りの後始末は続けます。初期化・本体の例外や終了コードを優先し、それらがなければ最初に失敗した終了関数の例外を返します。
- `thread_safe` は既定で偽です。実装と依存先の同時呼び出しが安全と確認できた関数だけ、`.thread_safe("関数名")` で宣言します。この指定は関数にロックを追加しません。

## 制約

以下は Rust SDK の制約です。XBN 製ライブラリの構造体には適用しません。

- 構造体の戻り値は、`int` などの基本型と入れ子の公開構造体だけで構成します。配列・辞書・Optional を含む構造体は返せません。
- 配列・辞書・Optional の戻り値に構造体は含められません。
- 型エイリアス、列挙型、集合、stream、資源ハンドル、関数値は受け渡せません。
- 矩形配列の次元数は128までです。
- 複合値のコピー1回につき、入れ子は128階層、コピー用データは256 MiBまでです。共有参照を展開した値など、処理する項目の数は16,777,216個までです。超過時は `ValueError` になります。
- 公開宣言は `api.json` の読み込み上限にも従います。深すぎる型宣言は SDK の生成時点で拒否します。
- Rust 側の固定サイズには宣言時の上限があります。各型と関数の引数・戻り値の合計は16 KiB、入れ子の最大経路と関数の合計は64 KiBまでです。固定サイズの見積もりに配列や辞書の要素数は含めません。スタックの過大な使用を防ぐための制約です。新規SDK生成には従来のプレーンな構造体の戻り値も含みます。発行済みの旧 `record_v1` は従来どおり読み込めます。
- 非公開フィールド、フィールドの既定値、コンストラクター、メソッド、インターフェースの実装、ジェネリック構造体は宣言できません。
- 公開関数ではオーバーロード、既定引数、ジェネリック、関数値を使えません。
- Rust の既定のリリースプロファイルを使います。`panic=abort` は使用できません。フル LTO や独自のグローバルアロケーターを使うライブラリは対象外です。
