# XBN のビルド手順

ビルドコマンドはリポジトリのルートで実行します。ビルド後のコマンド例は [CLI の使い方](CLI.md)を参照してください。

Rust 1.100.0 と C ツールチェーンを使います。対象は Linux GNU と macOS の ARM64・x86-64、および Windows の x86-64（MSVC）です。

## 配布用ビルド

各 OS で配布する `xbn` にはリンカとランタイムを組み込みます。生成先は `target/standalone/xbn` です。Windows での生成先は `target/standalone/xbn.exe` です。

配布先で `xbn build`、`xbn run`、`xbn test` を使うために、Rust、C コンパイラ、外部リンカ、別置きの XBN ランタイムを用意する必要はありません。macOS の配布先では SDK や Command Line Tools も不要です。

`run` と `test` で内蔵ランタイムを使う場合は `XBN_RUNTIME` を未設定にします。内蔵リンカは実行可能な一時ディレクトリに展開します。

### Linux

Rust GNU ツールチェーンに加え、`musl-gcc` とホスト CPU 向けの Rust musl ターゲットを用意します。

```sh
host=$(rustc -vV | sed -n 's/^host: //p')
rustup target add "${host%-gnu}-musl"
sh scripts/build-linux-standalone.sh
```

配布先は同じ CPU の GNU/Linux 環境です。配布用の `xbn` と内蔵リンカは GNU/Linux の共有ライブラリを使います。生成したプログラムは musl と XBN ランタイムを静的にリンクします。

### macOS

ホスト CPU 向けの Rust ツールチェーンに加え、Python 3 を用意します。

```sh
sh scripts/build-macos-standalone.sh
```

配布先は同じ CPU の Mac です。生成したプログラムは XBN ランタイムを静的にリンクし、macOS 標準の共有ライブラリを使います。

### Windows x86-64

ビルド環境に x86-64 MSVC の Rust、Visual Studio Build Tools、Windows SDK、Python 3 を用意します。MSYS2 の UCRT64 環境で `mingw-w64-ucrt-x86_64-gcc` と `mingw-w64-ucrt-x86_64-lld` をインストールします。UCRT64 の `bin` を PowerShell の PATH の先頭に追加します。

```powershell
rustup target add x86_64-pc-windows-gnu
python scripts/build-windows-standalone.py
.\target\standalone\xbn.exe build examples/hello.xbn
```

配布するファイルは `xbn.exe` です。リンク時に内蔵の LLVM LLD、XBN ランタイム、MinGW-w64 の起動コードとライブラリを一時ディレクトリに展開します。利用側では Visual Studio Build Tools や Windows SDK のインストールは不要です。

## 開発用ビルド

### Linux と macOS

開発用のコンパイラとランタイムをビルドします。開発用の `xbn run` と `xbn test` は、リンク時に `cc` とこのランタイムを使います。

macOS では Command Line Tools または Xcode を用意します。

```sh
if [ "$(uname -s)" = Darwin ]; then
    deployment_target=$(rustc --print deployment-target)
    export MACOSX_DEPLOYMENT_TARGET="${deployment_target#MACOSX_DEPLOYMENT_TARGET=}"
fi

cargo build --locked -p xbn -p xb-runtime
```

生成先は `target/debug/xbn` と `target/debug/libxb_runtime.a` です。macOS では環境変数で Rust と `cc` の最小 OS バージョンを揃えます。

外部リンクでは、既定で `xbn` と同じディレクトリから `libxb_runtime.a` を読みます。`XBN_RUNTIME` に同じバージョンのアーカイブのパスを指定すると、配布用の `xbn` でも `run` と `test` は `cc` でリンクします。

### Windows

Visual Studio Build Tools の C++ ビルドツールと Windows SDK を用意します。PowerShell で Windows x86-64（MSVC）向けにビルドします。

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --locked --target x86_64-pc-windows-msvc -p xbn -p xb-runtime
$env:Path = "$PWD\target\x86_64-pc-windows-msvc\debug;$env:Path"
xbn run examples/hello.xbn
```

`xbn build`、`xbn run`、`xbn test` は `link.exe` を使います。ランタイムは `xbn.exe` と同じディレクトリの `xb_runtime.lib` を読み込みます。別の場所に置く場合は `XBN_RUNTIME` で指定します。

## PATH の設定

次の例は Linux と macOS 向けです。

配布用のビルドを実行した場合は、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/standalone:$PATH"
```

開発用の `xbn` を使うシェルでは、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/debug:$PATH"
```

## 外部リンカでリンクする

Linux または macOS で開発用ビルドと PATH の設定を済ませたら、ソースからオブジェクトを生成し、ランタイムとともに `cc` に渡します。

```sh
xbn build --emit=obj examples/hello.xbn -o target/hello.o

runtime_build=$(cargo rustc --locked -p xb-runtime -- --print native-static-libs 2>&1) || {
    printf '%s\n' "$runtime_build" >&2
    exit 1
}
native_libs=$(printf '%s\n' "$runtime_build" | sed -n 's/^note: native-static-libs: //p')
# macOS の cc は libSystem を自動でリンクします。
if [ "$(uname -s)" = Darwin ]; then
    native_libs=$(printf '%s\n' "$native_libs" | sed -E 's/(^| )-lSystem( |$)/ /')
fi
cc target/hello.o target/debug/libxb_runtime.a $native_libs -o target/hello
./target/hello
```

サンプルの出力は `30` です。

## 処理系のテスト

- macOS では `cargo test --workspace --locked` と `sh tests/smoke.sh` を実行します。
- Linux ARM64 では `docker compose run --rm -T test` を実行します。
- Linux x86-64 では `XBN_TEST_ARCH=amd64 docker compose run --rm -T test` を実行します。
- Windows x86-64 では GitHub Actions の Windows CI を手動実行できます。ワークスペースのテストと、`build`、`run`、`test` のスモークテストを実行します。
