# Rust 製 XBN ライブラリを配布する

SDK は Rust 製ライブラリの開発者向けです。利用者は `.xbn.lib` を登録するだけで、Rust や SDK を必要としません。

## チュートリアル

整数 `42` を返すライブラリ `answer` を、XBN リポジトリとは別のプロジェクトで作ります。

### 1. プロジェクトを作る

#### SDK とコンパイラを用意する

この例では現行の XBN リポジトリ（v0.2.5、Rust 1.100.0）から SDK とコンパイラを用意します。配布版を使う場合は、配布先と同じタグの SDK ガイドと [rust-toolchain.toml](../../rust-toolchain.toml) に合わせてください。公開済みの v0.2.5 タグでは SDK の配置が異なります。

[ビルド手順](../../docs/BUILD.md) に従って、対象 OS の Rust と C ツールチェーンを用意します。空の作業ディレクトリで次を実行します。

```sh
git clone --branch main --depth 1 https://github.com/kyohx/xbn.git xbn-sdk
rustup toolchain install 1.100.0
```

現行 SDK と一致するコンパイラを、取得した `xbn-sdk` のソースから内蔵ビルドします。公開済みの Linux 配布版は [リリース](https://github.com/kyohx/xbn/releases) から取得できます。

macOS では作業ディレクトリから次を実行します。

```sh
(cd xbn-sdk && python3 scripts/build-local.py)
xbn="$PWD/xbn-sdk/target/standalone/xbn"
"$xbn" --version
```

Windows の PowerShell では次のとおりです。

```powershell
Push-Location xbn-sdk
python scripts/build-local.py
Pop-Location
$xbn = "$PWD\xbn-sdk\target\standalone\xbn.exe"
& $xbn --version
```

Linux では作業ディレクトリから次を実行します。

```sh
(cd xbn-sdk && host=$(rustc -vV | sed -n 's/^host: //p') && rustup target add "${host%-gnu}-musl" && sh scripts/build-linux-standalone.sh)
xbn="$PWD/xbn-sdk/target/standalone/xbn"
"$xbn" --version
```

いずれも `XBN v0.2.5` と表示されることを確認します。生成先を変更した場合は実際のパスを指定してください。

#### 4ファイルを作る

取得した SDK の隣に `answer` ディレクトリを作り、次の4ファイルを配置します。

```text
作業ディレクトリ/
  xbn-sdk/
  answer/
    Cargo.toml
    build.rs
    api.xbn
    src/
      lib.rs
```

**answer/Cargo.toml**

```toml
[package]
name = "answer"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["staticlib"]

[dependencies]
xb-library-sdk = { path = "../xbn-sdk/tools/xbn-sdk", version = "=0.2.5" }

[build-dependencies]
xb-library-sdk-publisher = { path = "../xbn-sdk/tools/xbn-sdk/publisher", version = "=0.2.5" }
```

**answer/build.rs**

```rust
fn main() {
    xb_library_sdk_publisher::Bindings::new("answer")
        .generate("api.xbn")
        .expect("valid native API");
}
```

**answer/api.xbn**

```xbn
pub func value() -> int
endfunc
```

**answer/src/lib.rs**

```rust
use xb_library_sdk::Error;
include!(concat!(env!("OUT_DIR"), "/xbn_exports.rs"));

fn value() -> Result<i64, Error> {
    Ok(42)
}
```

`api.xbn` には公開関数の宣言を書き、本体は空にします。`build.rs` が呼び出し用 Rust コードと API メタデータを生成します。`src/lib.rs` で同じ名前の関数を実装します。XBN の `int` に対応する Rust 型は `i64` です。

### 2. ビルドして配布ファイルを作る

#### 対応ターゲット

`.xbn.lib` には、利用側の XBN が生成する実行ファイルの OS・CPU・ABI に合うアーカイブを入れます。ホストの Rust ターゲットとは限りません。

| 利用先 | 出力ターゲット |
| --- | --- |
| macOS ARM64 | `aarch64-apple-darwin` |
| 配布版 Linux ARM64 | `aarch64-unknown-linux-musl` |
| 配布版 Linux x86-64 | `x86_64-unknown-linux-musl` |
| 開発版 Linux ARM64 | `aarch64-unknown-linux-gnu` |
| 開発版 Linux x86-64 | `x86_64-unknown-linux-gnu` |
| 配布版 Windows x86-64 | `x86_64-pc-windows-gnu` |
| 開発版 Windows x86-64 | `x86_64-pc-windows-msvc` |

配布版 Linux では musl 向けの C ツールチェーン、配布版 Windows では MinGW-w64（MSYS2 UCRT64）を用意します。開発版 Windows には MSVC と Windows SDK が必要です。macOS は Apple silicon 上で Command Line Tools または Xcode を使います。具体的な導入手順は [ビルド手順](../../docs/BUILD.md) を参照してください。

次の例はそれぞれの OS 上で対象 CPU 向けに実行します。クロスコンパイルする場合は、対象の Rust 標準ライブラリと C ツールチェーンも用意してください。

#### ホスト用のパッカーを作る

作業ディレクトリで、取得済みの同じ版の SDK から `xbn-sdk-pack` をビルドします。パッカーはライブラリを利用するターゲットではなく、作成に使うホスト用です。

Linux と macOS では次を実行します。

```sh
host=$(rustc +1.100.0 -vV | sed -n 's/^host: //p')
cargo +1.100.0 build --locked --release --target "$host" \
  --manifest-path xbn-sdk/Cargo.toml \
  --target-dir "$PWD/xbn-sdk/target/publisher" \
  -p xb-library-sdk-publisher --bin xbn-sdk-pack
packer="$PWD/xbn-sdk/target/publisher/$host/release/xbn-sdk-pack"
```

Windows の PowerShell では次のとおりです。

```powershell
$hostTriple = (rustc +1.100.0 -vV | Select-String '^host: ').ToString().Substring(6)
cargo +1.100.0 build --locked --release --target $hostTriple `
  --manifest-path xbn-sdk/Cargo.toml `
  --target-dir "$PWD\xbn-sdk\target\publisher" `
  -p xb-library-sdk-publisher --bin xbn-sdk-pack
$packer = "$PWD\xbn-sdk\target\publisher\$hostTriple\release\xbn-sdk-pack.exe"
```

#### 静的ライブラリをビルドする

Linux と macOS では作業ディレクトリで次を実行します。例は macOS ARM64 向けです。Linux 向けの場合は `target` を上表の値に置き換えます。

```sh
target=aarch64-apple-darwin
rustup target add --toolchain 1.100.0 "$target"
export XBN_SDK_METADATA_DIR="$PWD/answer/metadata/$target"
cargo +1.100.0 build --release --target "$target" \
  --manifest-path answer/Cargo.toml --target-dir "$PWD/answer/target"

"$packer" answer 0.1.0 "$XBN_SDK_METADATA_DIR/answer.api.json" \
  answer/answer.xbn.lib \
  "$target=$PWD/answer/target/$target/release/libanswer.a"
```

Windows の PowerShell（配布版向け GNU ターゲット）では次のとおりです。MSYS2 UCRT64 の GCC などが PATH から使える状態にしてください。

```powershell
$target = "x86_64-pc-windows-gnu"
rustup target add --toolchain 1.100.0 $target
$env:XBN_SDK_METADATA_DIR = "$PWD\answer\metadata\$target"
cargo +1.100.0 build --release --target $target `
  --manifest-path answer/Cargo.toml --target-dir "$PWD\answer\target"

& $packer answer 0.1.0 "$env:XBN_SDK_METADATA_DIR\answer.api.json" `
  answer/answer.xbn.lib `
  "$target=$PWD\answer\target\$target\release\libanswer.a"
```

開発版 Windows 向けに作る場合は `$target` を `x86_64-pc-windows-msvc` に、アーカイブ名を `answer.lib` に変えます。

初回のビルドでは Rust 依存関係の `answer/Cargo.lock` が生成されます。再ビルド時はこのファイルを保持し、Cargo に `--locked` を指定してください。生成物は次の場所にできます。

| 生成物 | 生成先（`answer/` からの相対パス） |
| --- | --- |
| Rust の静的ライブラリ | `target/<target>/release/libanswer.a` |
| MSVC の静的ライブラリ | `target/<target>/release/answer.lib` |
| API メタデータ | `metadata/<target>/answer.api.json` |
| XBN ライブラリ | `answer.xbn.lib` |

`xbn-sdk-pack` の引数は、モジュール名、ライブラリのバージョン、API メタデータ、出力先、1個以上の `ターゲット=静的ライブラリ` です。SDK のバージョンはパッカーが記録します。生成したメタデータは編集しません。

#### 複数ターゲットを1ファイルにまとめる

同じ `answer` プロジェクトを各対象環境でビルドし、対応する `metadata/<target>/answer.api.json` と静的ライブラリを1台の作業マシンに集めます。ターゲットごとのディレクトリを維持してください。すべての API メタデータが一致することを確認し、そのうち1つをパッカーに渡します。

次は配布版向け4環境を1つにまとめる例です。作業ディレクトリから実行します。

```sh
api=answer/metadata/aarch64-apple-darwin/answer.api.json
for target in aarch64-unknown-linux-musl x86_64-unknown-linux-musl x86_64-pc-windows-gnu; do
    cmp "$api" "answer/metadata/$target/answer.api.json" || exit 1
done
"$packer" answer 0.1.0 "$api" answer/answer.xbn.lib \
  "aarch64-apple-darwin=answer/target/aarch64-apple-darwin/release/libanswer.a" \
  "aarch64-unknown-linux-musl=answer/target/aarch64-unknown-linux-musl/release/libanswer.a" \
  "x86_64-unknown-linux-musl=answer/target/x86_64-unknown-linux-musl/release/libanswer.a" \
  "x86_64-pc-windows-gnu=answer/target/x86_64-pc-windows-gnu/release/libanswer.a"
```

Windows の PowerShell では `Get-FileHash` で各メタデータの SHA256 が一致することを確認します。`& $packer` と書き、上の例と同じ引数を渡します。

パッカーは各アーカイブの対象環境、公開シンボル、生成時の API 情報を照合します。利用時は XBN が出力ターゲットに合うアーカイブを選びます。該当するターゲットがなければリンクを拒否します。

#### ネイティブ依存とシステムライブラリ

ネイティブ依存は対象の OS・CPU・ABI 向けにビルドし、静的ライブラリに組み込んでください。配布版 Linux では musl と整合する静的ライブラリが必要です。Windows では GNU と MSVC を混在させません。Rust の既定のリンカ設定とリリースプロファイルを使い、XBN ランタイムをライブラリに別途リンクしないでください。

macOS のシステムライブラリやフレームワークに依存する場合は、利用するシンボルを JSON に記録します。次は CoreFoundation の公開関数を利用する場合の `system-imports.json` の例です。このチュートリアルの `answer` には不要です。

```json
{
  "aarch64-apple-darwin": [
    {
      "install_name": "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
      "symbols": ["_CFAbsoluteTimeGetCurrent"]
    }
  ]
}
```

`install_name` は公開システムライブラリのインストール名、`symbols` はリンクに必要なシンボルです。[macos-library-imports.py](../../scripts/macos-library-imports.py) は SDK とリンクした検証用実行ファイルを元に、この情報を抽出できます。

パッカーの出力先の直後に `--system-imports system-imports.json` を追加します。複数ターゲットのファイルでも同じ指定を使えます。この仕組みは macOS のシステムシンボルに限ります。実行先 OS に対象のシンボルが必要です。

#### 制約

- Intel Mac、Rosetta、Windows ARM64 など、対応表にない環境は対象外です。
- 任意の共有ライブラリを利用時に追加ロードする仕組みや、任意のリンカ引数は指定できません。
- 生成した API メタデータやアーカイブを別版の SDK のパッケージ作成に流用できません。
- パッカーの検査は誤った組み合わせを検出するもので、配布元を認証しません。配布ファイルは信頼できる経路で渡してください。

### 3. XBN から使う

作業ディレクトリに、ライブラリ作成用とは別の `app` ディレクトリを作ります。`answer.xbn.lib` を `app/lib/` にコピーします。

Linux と macOS では次を実行します。

```sh
mkdir -p app/lib
cp answer/answer.xbn.lib app/lib/
```

Windows の PowerShell では次のとおりです。

```powershell
New-Item -ItemType Directory -Force app/lib | Out-Null
Copy-Item answer/answer.xbn.lib app/lib/
```

**app/xbn.toml**

```toml
[dependencies]
answer = "lib/answer.xbn.lib"
```

**app/main.xbn**

```xbn
import answer

func main()
    print(answer.value())
endfunc
```

作業ディレクトリから実行します。Linux と macOS では次のとおりです。

```sh
(cd app && "$xbn" run main.xbn)
```

Windows の PowerShell では次のとおりです。

```powershell
Push-Location app
& $xbn run main.xbn
Pop-Location
```

出力は次のとおりです。

```text
42
```

実行ファイルを作るには、Linux と macOS では次を実行します。

```sh
(cd app && "$xbn" build main.xbn -o program && ./program)
```

Windows の PowerShell では次のとおりです。

```powershell
Push-Location app
& $xbn build main.xbn -o program.exe
.\program.exe
Pop-Location
```

出力は同じく `42` です。利用側がプログラムをビルドするときは XBN コンパイラ、XBN ソース、`xbn.toml`、`.xbn.lib` が必要です。内蔵ビルド版のコンパイラを使えば、Rust、SDK、パッカー、ネイティブのビルドツールは不要です。完成した実行ファイルを配布する際は XBN のソース、設定、ライブラリを同梱する必要はありません。実行先の OS・CPU はビルド対象と一致させます。

### 既存の words サンプル

以降の機能別の説明では [words のサンプル](../../tests/fixtures/library-sdk/words) も参照できます。これは XBN リポジトリ内にある複数機能のサンプルです。チュートリアルの `answer` には必要ありません。macOS ARM64 の場合、取得した XBN リポジトリのルートで次を実行して配布ファイルを作れます。

```sh
export CARGO_TARGET_DIR="$PWD/target"
target=aarch64-apple-darwin
export XBN_SDK_METADATA_DIR="$PWD/target/words-api/$target"
cargo build --release --target "$target" --manifest-path tests/fixtures/library-sdk/words/Cargo.toml
cargo run --locked -p xb-library-sdk-publisher --bin xbn-sdk-pack -- \
  words 0.1.0 "$XBN_SDK_METADATA_DIR/words.api.json" target/words.xbn.lib \
  "$target=$CARGO_TARGET_DIR/$target/release/libfixture_words.a"
```

利用側の `[dependencies]` に `words.xbn.lib` を登録すると、`import words` で呼び出せます。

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

Rust 側で配列・辞書・バイト列を受け取るときは、原則として読み取り専用の参照を使います。元の XBN の値を参照するため、必要な要素を読むだけなら全体をコピーする必要はありません。

例えば、一覧の先頭だけを取り出す関数を `api.xbn` に追加します。

```xbn
pub struct Request
    labels: str[]
    limit: int?
endstruct

pub func preview(request: Request) -> str[]
endfunc
```

Rust 側では SDK が生成した `xbn_views::Request` を受け取ります。`request.labels` は読み取り専用の配列です。`limit` が `None` なら全件を取得し、それ以外は指定された件数の文字列だけを取得します。

```rust
fn preview(request: xbn_views::Request<'_>) -> Result<Vec<String>, Error> {
    let count = match request.limit {
        Some(limit) => usize::try_from(limit)
            .map_err(|_| Error::value("invalid limit"))?,
        None => request.labels.len(),
    };
    request.labels.iter().take(count).collect()
}
```

この関数を words ライブラリに追加すると、利用側では次のように呼び出せます。戻り値は新しい配列です。元の配列には影響しません。

```xbn
import words

func main()
    let request = words.Request(["A", "B", "C"], 2)
    let result = words.preview(request)
    print(len(request.labels), len(result))
endfunc
```

出力は `3 2` です。

## Rust が所有する参照型を使う

複数回の関数呼び出しで同じ Rust のオブジェクトを使いたい場合は、参照型を登録します。前節の読み取り専用参照とは異なり、Rust が元の値を所有します。XBN からは公開関数やメソッドを通じて操作します。

### 参照型を登録する

`build.rs` の `Bindings` に `reference_type("Counter")` を追加します。他の設定がある場合は残してください。参照型を1つ登録する例は次のとおりです。

```rust
fn main() {
    xb_library_sdk_publisher::Bindings::new("words")
        .reference_type("Counter")
        .generate("api.xbn")
        .expect("valid native API");
}
```

`api.xbn` では、登録した名前を公開関数の引数や戻り値の型として使います。メソッドを使わない場合は構造体の宣言は不要です。

```xbn
pub func new_counter(initial: int) -> Counter
endfunc

pub func counter_get(value: Counter) -> int
endfunc

pub func counter_add(value: Counter, amount: int) -> int
endfunc
```

### Rust で実装する

`src/lib.rs` では、参照型とその値を自身で定義します。新しい値を返す関数は `NativeOwned::new()` を使い、XBN に所有権を移します。受け取る関数は `NativeRef` を使います。

```rust
use xb_library_sdk::{Error, NativeOwned, NativeRef};

struct Counter {
    value: i64,
}

fn new_counter(initial: i64) -> Result<NativeOwned<Counter>, Error> {
    Ok(NativeOwned::new(Counter { value: initial }))
}

fn counter_get(value: NativeRef<'_, Counter>) -> Result<i64, Error> {
    Ok(value.borrow()?.value)
}

fn counter_add(value: NativeRef<'_, Counter>, amount: i64) -> Result<i64, Error> {
    let mut counter = value.borrow_mut()?;
    counter.value = counter.value.checked_add(amount)
        .ok_or_else(|| Error::value("counter overflow"))?;
    Ok(counter.value)
}
```

`borrow()` は読み取り用の `Ref`、`borrow_mut()` は更新用の `RefMut` を `Result` で返します。どちらも返された値を破棄するまで借用を続けます。複数の読み取りは可能ですが、更新のための借用は読み取りや他の更新と重ねられません。

同じ参照を複数の引数で渡すこともできます。ただし、ある引数を更新用に借用したまま同じオブジェクトを別の引数から借用しようとすると、`ValueError` になります。

### XBN から使う

XBN 側では通常の参照型と同様に扱います。代入しても Rust のオブジェクトはコピーされません。

```xbn
import words

func main()
    let a: words.Counter = words.new_counter(10)
    let b = a
    print(words.counter_add(b, 5), words.counter_get(a))
endfunc
```

出力は `15 15` です。オブジェクトの生存期間は XBN の参照カウントと GC が管理します。最後の所有参照を失ったとき、Rust 側で値を一度だけ解放します。

[words の公開宣言と実装](../../tests/fixtures/library-sdk/words) にも参照型の例があります。

## 参照型にメソッドを追加する

参照型をメソッドで操作する場合も、`build.rs` での登録方法は同じです。ここでは前節とは別の `Counter` の実装例を使います。

### メソッドと契約の宣言

`api.xbn` に登録した型を `pub struct` として書き、そのメソッドを宣言します。フィールドやメソッド本体は書きません。次の例では、資源の終了処理を行う2つの組み込みインターフェースも実装します。

```xbn
pub struct Counter implements Closeable, ContextManager[Counter]
    func add(amount: int) -> Counter
    endfunc

    func value() -> int
    endfunc

    func close()
    endfunc

    func is_closed() -> bool
    endfunc

    func enter() -> Counter
    endfunc

    func exit()
    endfunc
endstruct

pub func new_counter(initial: int) -> Counter
endfunc
```

### Rust でメソッドを実装する

以下の Rust コードは同じ `src/lib.rs` に記述します。生成された呼び出し用コードの読み込みは、公開関数だけの場合と同じです。実装するメソッドは Rust の関連関数として定義し、第1引数に受け手の `NativeRef` を取ります。

```rust
use xb_library_sdk::{Error, NativeOwned, NativeRef, NativeReturn};

struct Counter {
    value: Option<i64>,
}

fn new_counter(initial: i64) -> Result<NativeOwned<Counter>, Error> {
    Ok(NativeOwned::new(Counter { value: Some(initial) }))
}

impl Counter {
    fn add<'call>(
        this: NativeRef<'call, Self>,
        amount: i64,
    ) -> Result<NativeReturn<'call, Self>, Error> {
        {
            let mut counter = this.borrow_mut()?;
            let value = counter.value.as_mut()
                .ok_or_else(|| Error::value("counter is closed"))?;
            *value = value.checked_add(amount)
                .ok_or_else(|| Error::value("counter overflow"))?;
        }
        Ok(this.into())
    }

    fn value(this: NativeRef<'_, Self>) -> Result<i64, Error> {
        this.borrow()?.value
            .ok_or_else(|| Error::value("counter is closed"))
    }
}
```

通常の値を返すメソッドは公開関数と同じ Rust 型を使います。参照型を返すメソッドの戻り値は `NativeReturn<'call, T>` です。例えば `Ok(this.into())` は呼び出し中の参照から XBN の新しい所有参照を作り、同じオブジェクトを返します。参照先そのものはコピーしません。Rust の新しいオブジェクトを返す場合は `Ok(NativeOwned::new(...).into())` を使います。

### Closeable の実装

この例では `Counter.value` を `Option<i64>` として持ち、`None` を終了済みの状態とします。`close()` は値を取り除き、`is_closed()` は状態を返します。

```rust
impl Counter {
    fn close(this: NativeRef<'_, Self>) -> Result<(), Error> {
        let _ = this.borrow_mut()?.value.take();
        Ok(())
    }

    fn is_closed(this: NativeRef<'_, Self>) -> Result<bool, Error> {
        Ok(this.borrow()?.value.is_none())
    }
}
```

実際の資源では、値を取り除くときに必要なクローズ処理も行います。この例では `close()` を何度呼んでも結果が変わらず、終了後の `add()` や `value()` は `ValueError` になります。

SDK は資源の終了状態を管理しません。終了済みの操作や再度のクローズの扱い、クローズ失敗時の状態はライブラリ作者が決めます。参照の解放と資源のクローズは別の処理です。クローズに失敗した場合も SDK が状態を変更することはありません。

### ContextManager の実装

`with` に渡すには `ContextManager[R]` を実装します。`enter() -> R` はブロック内で使う値を返し、`exit()` は終了処理を行います。`Closeable` だけを実装しても `with` を使えません。

```rust
impl Counter {
    fn enter<'call>(
        this: NativeRef<'call, Self>,
    ) -> Result<NativeReturn<'call, Self>, Error> {
        if this.borrow()?.value.is_none() {
            return Err(Error::value("counter is closed"));
        }
        Ok(this.into())
    }

    fn exit(this: NativeRef<'_, Self>) -> Result<(), Error> {
        Self::close(this)
    }
}
```

この例の `enter()` は元の参照先を返します。`R` には SDK が対応する別の値型や参照型を指定することもできます。`exit()` は `enter()` が返した値ではなく、元の管理対象に対して呼ばれます。

XBN 側では連続したメソッド呼び出しや `with` を使えます。

```xbn
import words

func main()
    let counter = words.new_counter(10)
    with c = counter
        print(c.add(amount=2).add(3).value())
        c.close()
    endwith
    print(is_closed(counter))
endfunc
```

出力は次のとおりです。

```text
15
true
```

明示的に `close()` を呼んだ場合でも、`with` の終了時には `exit()` を1回呼びます。`enter()` に失敗した場合は呼びません。終了時に例外が発生した場合は [既存の with の規則](../../docs/XBN-LANGUAGE-SPEC.md#63-with-によるクローズ)に従います。

最後の所有参照を失ったときは Rust の値を解放します。SDK がその際に `close()` や `exit()` を自動で呼ぶことはありません。資源の最終的な解放に必要な処理はライブラリ作者が Rust の値に実装します。

## ストリームを返す

検索結果などを1件ずつ処理する場合は、公開関数の戻り値を `stream[T]` にします。SDK が Rust のイテレーター（順次値を生成する処理）を XBN のストリームに変換します。

`api.xbn` に0から指定件数の整数を返す関数を追加する例です。

```xbn
pub func numbers(count: int) -> stream[int]
endfunc
```

Rust 側では `NativeStream::new()` にイテレーターを渡します。関数の呼び出し時に引数を検査し、イテレーターを作ります。ストリームが値を求めるまでイテレーターの `next()` は呼ばれません。

```rust
use xb_library_sdk::{Error, NativeStream};

fn numbers(count: i64) -> Result<NativeStream<i64>, Error> {
    if count < 0 {
        return Err(Error::value("negative count"));
    }
    Ok(NativeStream::new((0..count).map(Ok)))
}
```

XBN 側では通常の `for` で反復します。次の例は10件分のストリームを作り、最初の2件だけを取り出します。

```xbn
import words

func main()
    let values = words.numbers(10)
    for n in values
        print(n)
        if n == 1 then
            break
        endif
    next
    print(is_closed(values))
endfunc
```

出力は次のとおりです。

```text
0
1
true
```

### 要素と終端

イテレーターの型は `Iterator<Item = Result<T, Error>> + 'static` です。要素の Rust 型 `T` は[値とエラーの扱い](#値とエラーの扱い)の所有値の対応に従います。例えば `stream[int?]` では `NativeStream<Option<i64>>` を返します。

| Rust の `next()` の戻り値 | XBN の動作 |
| --- | --- |
| `Some(Ok(value))` | 1件の値を渡す |
| `None` | 反復を終える |
| `Some(Err(error))` | 例外を送出して反復を終える |

Optional の要素で `Some(Ok(None))` を返すと、XBN の `null` を1件渡します。終端とは区別します。要素の変換に失敗した場合や `next()` で panic が起きた場合も、その値を求めた `for` に例外を伝えます。SDK は全件の収集や次の要素の先読みを行いません。

### 終了処理と所有権

呼び出すたびに新しいイテレーターを作れます。同じストリームを別の変数へ代入した場合は、反復位置と閉じた状態を共有します。反復中の同じストリームを別の `for` で処理しようとすると `ValueError` になります。終了済みのストリームの反復は0件です。

反復の終了や `break`、`return`、例外、通常のプログラム終了要求では、SDK がイテレーターを破棄します。最後の所有参照が失われた場合（GC による回収を含む）は、まだ反復されていないイテレーターも破棄します。イテレーターやその所有値の `Drop` を呼ぶのは一度だけです。資源の解放処理は Rust の所有値に実装してください。

ランタイムからの破棄で panic が起きても C ABI の外へ伝えず、XBN の例外にも変換しません。破棄をやり直すこともありません。即時終了や Rust の abort では後始末を保証しません。

`is_closed(values)` はストリームの状態を確認するだけで、`next()` を呼びません。作成直後や最後の値を受け取った直後（反復終了前）は `false` です。ストリームのために `Closeable` を実装する必要はありません。

### メソッドからストリームを返す

Rust 製の参照型のメソッドの戻り値にも `stream[T]` を指定できます。Rust 側では `NativeReturn` ではなく `NativeStream<T>` を返します。受け手の借用はメソッド内で終え、イテレーターが必要とするデータは Rust の所有値として保持します。

`ContextManager[stream[T]]` も宣言できます。この場合、`with` の終了時には元の管理対象の `exit()` を呼びます。返されたストリームに自動で終了処理を行う契約ではありません。ストリームは `for` の終了や最後の所有参照の解放により破棄されます。

### ストリームの制約

- SDK の境界では `stream[T]` を公開関数またはメソッドの直接の戻り値に指定する場合だけ使えます。引数や複合型の内部には含められません。
- 要素に構造体、Rust 製の参照型、集合、列挙型、型エイリアス、関数値、資源ハンドル、別のストリームを含められません。要素には基本型、Optional、配列、辞書を使えます。
- イテレーターに `NativeRef` や読み取り専用参照など、呼び出し中だけ有効な借用を保持できません。必要なデータを所有値に変換して渡します。
- ストリームの戻り値を持つ公開関数に `thread_safe` を指定できません。`NativeStream` を他スレッドへ渡したり、共有したりできません。
- `stream[T]` 自体の明示的な `close()` や `with`、終了済みストリームの再開には対応していません。

## 値とエラーの扱い

| XBN | Rust の引数 | Rust の戻り値 |
|---|---|---|
| `int` | `i64` | `i64` |
| `float` | `f64` | `f64` |
| `bool` | `bool` | `bool` |
| `byte` | `u8` | `u8` |
| `str` | `String` | `String` |
| `bytes` | `BytesRef<'call>` | `Vec<u8>` |
| `T[]` | `ArrayRef<'call, T>` | `Vec<T>` |
| `T[,]`、`T[,,]` など | `MatrixRef<'call, T, N>` | `Array<T, N>` |
| `dict[K, V]` | `DictRef<'call, K, V>` | `Vec<(K, V)>` |
| `T?` | `Option<T>` | `Option<T>` |
| 構造体 `S?` | `Option<Box<S>>` | 対象外 |
| 公開構造体 `S` | `xbn_types::S` または `xbn_views::S<'call>` | `xbn_types::S` |
| Rust 製の参照型 `R` | `NativeRef<'call, R>` | `NativeOwned<R>` |
| `stream[T]` | 対象外 | `NativeStream<T>` |
| 戻り値なし | — | `()` |

参照型 `R` はライブラリが定義した Rust の型です。表の戻り値は通常の公開関数の場合です。参照型を返すメソッドは `NativeReturn<'call, R>` を使います。ストリームの要素には対応する所有値の型を指定します。

この表の `BytesRef` は読み取り専用参照方式のモジュールで使う型です。互換性のため、従来方式では `Vec<u8>` を使います。適用条件は[制約](#制約)を参照してください。`Array` と各参照型は `xb_library_sdk` にあります。

`T`、`K`、`V` は引数・戻り値それぞれの Rust 型に置き換えます。例えば `int[][]` の引数は `ArrayRef<'call, ArrayRef<'call, i64>>`、戻り値は `Vec<Vec<i64>>` です。

構造体のフィールドに配列・辞書・バイト列が含まれる場合、入れ子の構造体も含めて該当する引数の型を `xbn_views::S<'call>` とします。参照型のフィールドは読み取り専用の参照、整数や文字列などは Rust の値として受け取ります。これらの参照型を含まない構造体の引数には `xbn_types::S` を使います。

Optional の `null` は `None`、値があれば `Some(value)` です。空の配列などと `None` は区別します。構造体を直接包む Optional だけは `Option<Box<S>>` を使います。`S` は対応する構造体の Rust 型です。これにより再帰的な構造体も表現できます。

### 読み取り専用参照を使う

配列・辞書・バイト列の読み取り専用参照では、`len()` は要素数、`is_empty()` は空かどうかを返します。添字は0始まりです。

| 参照型 | 要素の取得 |
|---|---|
| `ArrayRef<'call, T>` | `get(index: usize) -> Result<T, Error>` |
| `MatrixRef<'call, T, N>` | `get(indices: [usize; N]) -> Result<T, Error>` |
| `DictRef<'call, K, V>` | `get(key: &K) -> Result<Option<V>, Error>` |
| `BytesRef<'call>` | `get(index: usize) -> Result<u8, Error>` |

矩形配列の `N` は次元数です。`shape() -> [usize; N]` で各次元の長さを取得できます。`get([1, 2])` は2行目の3列目の要素を読み取ります。配列の添字が範囲外なら `ValueError` になります。

辞書の `get()` は、キーがなければ `Ok(None)` を返します。例えば `dict[str, int?]` で存在するキーに `null` を格納した場合は `Ok(Some(None))` です。辞書のキーは `int`、`bool`、`byte`、`str` のいずれかです。

いずれの参照型も `iter()` で要素を順に読み取れます。各要素は `Result<T, Error>`、バイト列なら `Result<u8, Error>` です。辞書では `Result<(K, V), Error>` を挿入順に返します。矩形配列では最後の次元の添字が最も速く変わる順序で反復します。

### 編集・保存するためにコピーする

配列、辞書、バイト列を編集したり呼び出し後も保存したりするなら、参照の `to_owned()` を呼びます。値を入れ子までコピーして、Rust が所有する値を取得できます。

```rust
let mut labels = request.labels.to_owned()?;
labels.push("D".to_owned());
```

`to_owned()` が成功すると、一次元配列は `Vec<T>`、矩形配列は `Array<T, N>` を取得できます。辞書なら `Vec<(K, V)>`、バイト列なら `Vec<u8>` です。実際の戻り値はそれぞれ `Result<所有値の型, Error>` になります。例えば構造体の配列のコピーは `Vec<xbn_types::S>` になります。

構造体の読み取り専用参照には、構造体全体をコピーする `to_owned()` はありません。必要なフィールドを選んでコピーしてください。

同じ配列などを複数の場所から参照していても、コピー後はそれぞれ独立した値になります。循環参照を含む値は、必要な要素を有限回読み取ることはできますが、全体をコピーしようとすると `ValueError` になります。構造体・Optional の入れ子を一度に読み出せる深さにも上限があります。

### 戻り値とエラー

矩形配列の戻り値は Rust の所有値 `Array<T, N>` を使います。`shape: [usize; N]` には各次元の長さを、`elements: Vec<T>` には全要素を順に格納します。例えば、2行3列の `int[,]` は次の Rust 値で表せます。

```rust
xb_library_sdk::Array {
    shape: [2, 3],
    elements: vec![1_i64, 2, 3, 4, 5, 6],
}
```

辞書では Rust 側の組の順序を XBN の挿入順とします。重複キーを含む辞書や、各次元の長さの積が要素数と一致しない矩形配列を返すと `ValueError` になります。

- 文字列・バイト列・複合値の戻り値は XBN ランタイムで新しく確保します。全フィールドや要素の変換が成功した場合だけ公開します。途中で失敗した場合は確保済みの値を解放します。
- 受け取った後に配列などの参照を共有する [XBN の代入規則](../../docs/XBN-LANGUAGE-SPEC.md#構造体)は変更しません。
- ライブラリに XBN ランタイムをリンクしたり、XBN の内部ポインターを保持したりしません。
- `Err(Error::value(...))` は XBN の `ValueError`、`Err(Error::new(...))` は `Error` になります。Rust の panic は呼び出し境界で捕捉し、XBN の `Error` に変換します。ランタイムによる Rust のオブジェクトの解放中に panic した場合は捕捉しますが、XBN の例外には変換しません。Rust の既定の panic フックは標準エラーに出力することがあります。プロセスの強制終了やメモリ不足は捕捉できません。
- `Bindings::initialize` と `finalize` で、引数なしの初期化・終了関数を指定できます。初期化を始めたモジュールは、初期化の途中で失敗しても後始末の対象です。終了関数は取得済みの資源だけを解放してください。初期化していないモジュールの終了関数は呼びません。
- 終了関数は初期化と逆の順に呼びます。終了関数に失敗しても残りの後始末は続けます。初期化・本体の例外や終了コードを優先し、それらがなければ最初に失敗した終了関数の例外を返します。
- `thread_safe` は既定で偽です。実装と依存先の同時呼び出しが安全と確認できた関数だけ、`.thread_safe("関数名")` で宣言します。この指定は関数にロックを追加しません。
- `net.SharedTcpStream` を公開関数の引数や戻り値に指定できません。XBNの標準入力の同時読み取り制御はRustが直接標準入力を操作する場合には適用されません。競合の防止はライブラリ作者が担当します。

## Rust 製の参照型の制約

- XBN から直接生成できません。Rust の値の生成は公開関数やメソッドを経由します。フィールドへの直接アクセス、コンストラクター、プロパティ、JSON からの生成は対象外です。
- 整数や生ポインターへ変換できません。型名が同じでも、異なるライブラリで登録した型は別の型です。
- SDK の境界では登録した参照型をそのまま引数や戻り値に指定します。参照型を含む配列・辞書・Optional・構造体を境界で受け渡せません。XBN 内のこれらの型には格納できます。
- `NativeRef` と借用した `Ref`・`RefMut` は呼び出し中だけ有効です。そのまま戻り値にしたり、呼び出し後まで保持したりできません。メソッドの参照型の戻り値には `NativeReturn` を使います。`NativeOwned`、`NativeRef`、`NativeReturn` は他スレッドへ渡せません。
- Rust 側のオブジェクトは `'static` の型とします。短命な借用や XBN の管理対象参照を内部に保持できません。Rust のオブジェクト同士の所有関係や解放はライブラリ作者が管理します。
- 参照型を引数または戻り値に持つ関数や参照型のメソッドには `thread_safe` を指定できません。XBN に渡した参照型もスレッド間で移動・共有できません。Rust から XBN へのコールバックは対象外です。
- XBN 製の外部ライブラリの公開 API に Rust 製の参照型を含められません。
- 参照型のメソッドにオーバーロード、既定引数、ジェネリックは使えません。利用者定義インターフェースの宣言や実装も対象外です。
- `Closeable` と `ContextManager[R]` は組み込みの契約を明示的に実装する必要があります。同名の契約を定義しても、組み込み関数や `with` の対象にはなりません。
- SDK は閉状態を自動管理せず、最後の参照を解放するときにも `close()` や `exit()` を強制しません。終了済みの操作を拒否する処理やクローズの再実行の扱いはライブラリ作者の責務です。

## 制約

以下は Rust SDK の制約です。XBN 製ライブラリの構造体には適用しません。

- 読み取り専用参照から XBN 側の元の値を更新できません。編集したい場合はコピーを取得します。 読み取り専用なのは Rust の参照だけです。呼び出し終了後は XBN 側の元の値や別名から通常どおり編集できます。
- 読み取り専用参照は Rust 関数の実行中、呼び出したスレッド内だけで使えます。関数の戻り値、他スレッド、呼び出し後まで残る変数に渡せません。読み取り専用参照を持つ状態で XBN のコードを呼び直すこともできません。
- 互換性のため、`api.json` に `"native_value_abi": "read_only_v1"` がない従来方式の `bytes` 引数は `Vec<u8>` です。ストリームの要素に複合型を指定した場合も読み取り専用参照方式になります。XBN の `bytes` は可変で参照を共有する型です。読み取り専用参照方式のモジュールでは、単独の `bytes` 引数も `BytesRef<'call>` になります。
- 構造体の戻り値は、`int` などの基本型と入れ子の公開構造体だけで構成します。配列・辞書・Optional を含む構造体は返せません。
- 配列・辞書・Optional の戻り値に構造体は含められません。
- 型エイリアス、列挙型、集合、XBN 標準の資源ハンドル、関数値は受け渡せません。ストリームの対応範囲は[ストリームを返す](#ストリームを返す)を参照してください。
- 矩形配列の次元数は128までです。
- 入れ子の構造体や Optional を一度に読み出す深さは128階層までです。所有値へのコピーや戻り値の変換にも同じ深さの上限を適用します。読み取り専用参照をたどる操作の回数には上限を設けません。
- 読み取り専用参照のコピーと複合戻り値の変換1回につき、コピー用データは256 MiBまでです。共有参照を展開した値など、処理する項目の数は16,777,216個までです。超過時は `ValueError` になります。
- 公開宣言は `api.json` の読み込み上限にも従います。深すぎる型宣言は SDK の生成時点で拒否します。
- Rust 側の所有値と読み取り専用参照の固定サイズには宣言時の上限があります。各型と関数の引数・戻り値の合計は16 KiB、入れ子の最大経路と関数の合計は64 KiBまでです。固定サイズの見積もりに配列や辞書の要素数は含めません。スタックの過大な使用を防ぐための制約です。新規SDK生成には従来のプレーンな構造体の戻り値も含みます。発行済みの旧 `record_v1` は従来どおり読み込めます。
- Rust SDK の値型の公開構造体には、非公開フィールド、フィールドの既定値、コンストラクター、メソッド、インターフェースの実装、型パラメータを宣言できません。
- 公開関数ではオーバーロード、既定引数、ジェネリック、関数値を使えません。
- Rust の既定のリリースプロファイルを使います。`panic=abort` は使用できません。フル LTO や独自のグローバルアロケーターを使うライブラリは対象外です。
