# XBN のビルド手順

ビルドコマンドはリポジトリのルートで実行します。ビルド後のコマンド例は [CLI の使い方](CLI.md)を参照してください。

対象は Linux GNU と macOS の ARM64・x86-64 で、Rust 1.100.0 と C ツールチェーンを使います。macOS では Command Line Tools または Xcode を用意します。

## 配布用ビルド

配布する `xbn` にはリンカとランタイムを組み込みます。どちらの OS でも生成先は `target/standalone/xbn` です。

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

## 開発用ビルド

開発用のコンパイラとランタイムをビルドします。開発用の `xbn run` と `xbn test` は、リンク時に `cc` とこのランタイムを使います。

```sh
if [ "$(uname -s)" = Darwin ]; then
    deployment_target=$(rustc --print deployment-target)
    export MACOSX_DEPLOYMENT_TARGET="${deployment_target#MACOSX_DEPLOYMENT_TARGET=}"
fi

cargo build --locked -p xbn -p xb-runtime
```

生成先は `target/debug/xbn` と `target/debug/libxb_runtime.a` です。macOS では環境変数で Rust と `cc` の最小 OS バージョンを揃えます。

外部リンクでは、既定で `xbn` と同じディレクトリから `libxb_runtime.a` を読みます。`XBN_RUNTIME` に同じバージョンのアーカイブのパスを指定すると、配布用の `xbn` でも `run` と `test` は `cc` でリンクします。

## PATH の設定

配布用のビルドを実行した場合は、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/standalone:$PATH"
```

開発用の `xbn` を使うシェルでは、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/debug:$PATH"
```

## 外部リンカでリンクする

開発用ビルドと PATH の設定を済ませたシェルで、ソースからオブジェクトを生成し、ランタイムとともに `cc` に渡します。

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
