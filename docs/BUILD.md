# XBN のビルド手順

ビルドコマンドはリポジトリのルートで実行します。ビルド後のコマンド例は [CLI の使い方](CLI.md)を参照してください。テストと CI の手順は [テストと CI](TEST-CI.md)を参照してください。

Rust 1.100.0 と C ツールチェーンを使います。対象は Linux GNU の ARM64・x86-64、macOS の ARM64、および Windows の x86-64（MSVC）です。

## リンカ・ランタイム内蔵ビルド

リリース成果物として配布する対象は Linux ARM64・x86-64 です。macOS ARM64 と Windows x86-64 ではローカルでビルドします。

内蔵ビルドでは `xbn` にリンカとランタイムを組み込みます。生成先は `target/standalone/xbn` です。Windows での生成先は `target/standalone/xbn.exe` です。

生成したバイナリで `xbn build`、`xbn run`、`xbn test` を使うために、Rust、C コンパイラ、外部リンカ、別置きの XBN ランタイムを用意する必要はありません。生成した macOS のバイナリは SDK や Command Line Tools も使いません。

`run` と `test` で内蔵ランタイムを使う場合は `XBN_RUNTIME` を未設定にします。内蔵リンカは実行可能な一時ディレクトリに展開します。

### Linux

ARM64 または x86-64 の GNU/Linux 上で、実行する CPU 向けにビルドします。以下のパッケージ導入例は、CI と同じ Debian 12（bookworm）向けです。他のディストリビューションでは、同等のツールを各 OS のパッケージ管理手順に従って導入してください。

#### 1. 必要なツールを導入する

[Debian の公式パッケージ管理手順](https://www.debian.org/doc/manuals/debian-reference/ch02.en.html#_basic_package_management_operations_with_the_commandline)に沿って、C ツールチェーン、musl 向けの GCC、Python、Rust の導入に使う curl と証明書を用意します。パッケージの導入には管理者権限を使います。

```sh
sudo apt update
sudo apt install build-essential binutils musl-tools python3 curl ca-certificates
```

`build-essential` は GCC などのビルドツール、`binutils` は `strip` などのバイナリ処理ツールを含みます。[musl-tools](https://packages.debian.org/bookworm/musl-tools)は、静的リンクに使う C 標準ライブラリ musl 向けの `musl-gcc` を提供します。Python は 3.11 以降が必要です。[Python の Linux 向け公式案内](https://docs.python.org/3/using/unix.html)も参照してください。

続いて [Rust の公式インストール手順](https://rust-lang.org/tools/install/)に沿って、rustup を導入します。rustup は Rust と Cargo を管理するツールです。

#### 2. 環境を確認してビルドする

導入後はターミナルを開き直し、リポジトリのルートに移動して次を実行します。

```sh
uname -m
rustup toolchain install 1.100.0
rustc -vV
cc --version
musl-gcc --version
strip --version
python3 --version
```

`uname -m` が `aarch64` または `x86_64`、Rust が `1.100.0` であることを確認します。Rust の `host` は CPU に応じて `aarch64-unknown-linux-gnu` または `x86_64-unknown-linux-gnu` を使います。C ツールのバージョンと、Python `3.11` 以降が表示されれば準備完了です。Rust の使用バージョンは [`rust-toolchain.toml`](../rust-toolchain.toml)で指定しています。

[Rust のターゲット追加手順](https://rust-lang.github.io/rustup/cross-compilation.html)に沿って、ホスト CPU に対応する musl ターゲットを追加してからビルドします。初回のターゲット追加にはネットワーク接続が必要です。

```sh
host=$(rustc -vV | sed -n 's/^host: //p')
rustup target add "${host%-gnu}-musl"
sh scripts/build-linux-standalone.sh
```

#### 3. 生成したコンパイラを確認する

生成先は `target/standalone/xbn` です。リポジトリのルートで次を実行し、バージョンとサンプルの出力 `30` を確認します。

```sh
./target/standalone/xbn --version
./target/standalone/xbn run examples/hello.xbn
```

配布先は同じ CPU の GNU/Linux 環境です。配布用の `xbn` と内蔵リンカは GNU/Linux の共有ライブラリを使います。生成したプログラムは musl と XBN ランタイムを静的にリンクします。

#### Apple Silicon 上の Linux x86-64 の検証

Colima の Rosetta を使う Linux x86-64 環境では、`posix_spawn()` が存在しない実行ファイルの起動に成功したと報告することがあります。子プロセスの終了コードは127です。このため、`system.run()` の `ProcessError` を確認するスモークテストが失敗します。Rust と C だけでも再現する、エミュレーション環境の問題です。

Rosetta 上の Linux x86-64 は正式な動作検証の対象外です。Apple Silicon 上では Linux ARM64 のテストを実行します。Linux x86-64 の全テストはネイティブ環境で実施してください。GitHub Actions の Linux x86-64 CI でも確認できます。実行方法は [テストと CI](TEST-CI.md#処理系のテスト)を参照してください。

### macOS ARM64 のローカルビルド

Apple Silicon の Mac で、ARM64 ネイティブのターミナルを使います。Intel Mac と Rosetta 上の実行は対象外です。

#### 1. 必要なツールを導入する

1. [Apple の公式手順](https://developer.apple.com/documentation/xcode/installing-the-command-line-tools/)に沿って、ターミナルで `xcode-select --install` を実行します。表示された画面から Command Line Tools を導入すると、Clang と macOS SDK が揃います。Xcode に含まれるツールも使えます。
2. [Rust の公式インストール手順](https://rust-lang.org/tools/install/)に沿って、rustup を導入します。rustup は Rust と Cargo を管理するツールです。
3. [Python の macOS 向けダウンロードページ](https://www.python.org/downloads/macos/)から、Python 3.11 以降の「macOS installer」を取得して実行します。

#### 2. 環境を確認してビルドする

導入後はターミナルを開き直し、リポジトリのルートに移動して次を実行します。

```sh
uname -m
rustup toolchain install 1.100.0
rustc -vV
python3 --version
xcrun --sdk macosx --show-sdk-path
```

`uname -m` が `arm64`、Rust が `1.100.0`、`host` が `aarch64-apple-darwin` であることを確認します。Python は `3.11` 以降、最後のコマンドは SDK のパスを表示すれば準備完了です。Rust の使用バージョンはリポジトリの [`rust-toolchain.toml`](../rust-toolchain.toml)で指定しています。

```sh
python3 scripts/build-local.py
```

スクリプトは Rust の版・ホストCPU、SDK、Clang、内蔵するリンカを確認してビルドします。ツールが不足する場合は対処を表示し、非ゼロで終了します。

#### 3. 生成したコンパイラを確認する

生成先は `target/standalone/xbn` です。リポジトリのルートで次を実行し、バージョンとサンプルの出力 `30` を確認します。

```sh
./target/standalone/xbn --version
./target/standalone/xbn run examples/hello.xbn
```

生成したプログラムは XBN ランタイムを静的にリンクし、macOS 標準の共有ライブラリを使います。 配布版の製造時に Rust の外部公開定義を保ったまま ThinLTO を行い、単一のランタイムを内蔵します。外部 Rust ライブラリを使う場合も、利用者のビルド時には SDK や LTO 処理は不要です。

### Windows x86-64 のローカルビルド

Windows x86-64 上で、Windows 向けの Rust と Python を使います。MSYS2 のツール導入には「MSYS2 UCRT64」、XBN のビルドには PowerShell を使います。

#### 1. 必要なツールを導入する

1. [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)をダウンロードし、インストーラーで「C++ によるデスクトップ開発」を選びます。MSVC の x64/x86 ビルドツールと Windows SDK を含めて導入します。画面の操作は [Microsoft の公式手順](https://learn.microsoft.com/en-us/cpp/build/vscpp-step-0-installation)を参照してください。
2. [Rust の公式インストール手順](https://rust-lang.org/tools/install/)から x64 向けの `rustup-init.exe` を取得して実行します。ホストには `x86_64-pc-windows-msvc` を使います。
3. [Python の Windows 向け公式手順](https://docs.python.org/3/using/windows.html)に沿って、Python 3.11 以降を導入します。PowerShell で `python` コマンドを使えるようにします。
4. [MSYS2 の公式手順](https://www.msys2.org/)に沿って x86_64 向けのインストーラーを実行します。以下は標準の `C:\msys64` に導入した場合の手順です。

スタートメニューから「MSYS2 UCRT64」を開き、[公式の更新手順](https://www.msys2.org/docs/updating/)に従ってパッケージを更新します。

```sh
pacman -Syu
```

更新中に端末の終了を求められたら、画面の指示に従います。その後「MSYS2 UCRT64」を開き直して `pacman -Syu` を再実行し、残りの更新を完了します。更新後、同じ端末で GCC と LLVM LLD を導入します。

```sh
pacman -S --needed mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-lld
```

#### 2. 環境を確認してビルドする

ここからは PowerShell を新しく開き、リポジトリのルートに移動して実行します。

```powershell
rustup toolchain install 1.100.0
rustc -vV
python --version
```

Rust が `1.100.0`、`host` が `x86_64-pc-windows-msvc`、Python が `3.11` 以降であることを確認します。Rust の使用バージョンは [`rust-toolchain.toml`](../rust-toolchain.toml)で指定しています。

MSYS2 を `C:\msys64` 以外に導入した場合は、同じ PowerShell で `MSYS_ROOT` に実際の導入先を設定します。たとえば `D:\msys64` に導入した場合は次を実行します。

```powershell
$env:MSYS_ROOT = 'D:\msys64'
```

次のコマンドでビルドします。

```powershell
python scripts/build-local.py
```

スクリプトは MSYS2 の `ucrt64/bin` を検出し、子プロセスの PATH を設定します。探索順は `MSYS_ROOT`、PATH 上の GCC、`C:\msys64` です。不足している Rust GNU ターゲットは自動で追加するため、初回の追加にはネットワーク接続が必要です。MSVC と Windows SDK は、小さな Rust プログラムのリンクで確認します。確認やビルドに失敗すると、対処または失敗したコマンドを表示し、非ゼロで終了します。

#### 3. 生成したコンパイラを確認する

生成先は `target/standalone/xbn.exe` です。リポジトリのルートで次を実行し、バージョンとサンプルの出力 `30` を確認します。

```powershell
.\target\standalone\xbn.exe --version
.\target\standalone\xbn.exe run examples/hello.xbn
```

リンク時に内蔵の LLVM LLD、XBN ランタイム、MinGW-w64 の起動コードとライブラリを一時ディレクトリに展開します。利用時には Visual Studio Build Tools や Windows SDK を必要としません。

`CARGO_TARGET_DIR` を設定した場合は、各OSともそのディレクトリの `standalone` 配下へ生成します。上記の動作確認コマンドも、設定した生成先のパスに置き換えてください。macOS と Windows のローカルビルドはリポジトリ内の既存スクリプトを呼び出し、成功すると生成したバイナリの絶対パスを表示します。

## GitHub Release の公開

`vX.Y.Z` 形式のタグを push すると、GitHub Actions の `Linux release` が起動します。Linux のリリースビルドと macOS CI、Windows CI を実行します。通常の CI はリリースとは別に動きます。起動条件は[テストと CI](TEST-CI.md#ci-の起動と結果確認)を参照してください。

### バージョンを更新してタグを push する

1. `Cargo.toml` の `workspace.package.version` を更新します。
2. `cargo update --workspace` で `Cargo.lock` を更新し、両ファイルをコミットして `main` に反映します。
3. バージョンを反映した `main` のコミットで、Linux・macOS・Windows の自動検証の成功を確認してから、タグを付けて push します。次の例では `0.2.0` を公開します。

```sh
git fetch origin main
git tag -a v0.2.0 origin/main -m v0.2.0
git push origin refs/tags/v0.2.0
```

タグと Cargo のバージョンが一致すると、タグのコミットから Linux GNU の ARM64 版と x86-64 版をビルドします。通常の Linux CI が `main` に保存した互換キャッシュがあれば、依存パッケージと sccache を再利用します。

両方のアーカイブを展開し、`xbn --version` とスモークテストが通り、macOS CI と Windows CI も成功すると GitHub Release を公開します。添付ファイルは `xbn-vX.Y.Z-<target>.tar.gz` が2つと `SHA256SUMS` です。

### 失敗した実行を再実行する

失敗したタグの扱いは `Delete tag after release failure` のログで確認します。

- [不変リリース](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)が有効で、タグの参照先に変更がなく、同じタグのリリースや下書きもない場合に限り、自動削除します。
- 設定が無効な場合や、ワークフローのトークンで設定を確認できない場合は、タグを残します。[設定の確認](https://docs.github.com/en/rest/repos/repos#check-if-immutable-releases-are-enabled-for-a-repository)には管理設定の読み取り権限が必要です。自動削除のために権限を追加する必要はありません。

一時的な失敗でタグが残っていれば、公開状態と参照先を確認してから、GitHub Actions で元の実行を再実行します。タグが自動削除された場合は、同じタグを再度 push します。同じコミットで作成した下書きは再利用できます。

タグと Cargo のバージョンが不一致の場合やソースの修正が必要な場合は、修正をコミットして新しいバージョンタグを作成します。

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

リンカ・ランタイム内蔵ビルドを実行した場合は、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/standalone:$PATH"
```

開発用の `xbn` を使うシェルでは、リポジトリのルートで次を実行します。

```sh
export PATH="$PWD/target/debug:$PATH"
```

## 外部リンカでリンクする

Linux または macOS で開発用ビルドと PATH の設定を済ませたら、ソースからオブジェクトを生成し、ランタイムとともに `cc` に渡します。

Linux では、開発版の `xbn run` と `xbn test` が外部リンカを使う際に `-Wl,--gc-sections` を指定します。手動でリンクする場合も次の例のように指定すると、使用しないランタイムのセクションを実行ファイルから除去できます。

```sh
xbn build --emit=obj examples/hello.xbn -o target/hello.o

runtime_build=$(cargo rustc --locked -p xb-runtime -- --print native-static-libs 2>&1) || {
    printf '%s\n' "$runtime_build" >&2
    exit 1
}
native_libs=$(printf '%s\n' "$runtime_build" | sed -n 's/^note: native-static-libs: //p')
if [ "$(uname -s)" = Linux ]; then
    native_libs="-Wl,--gc-sections $native_libs"
elif [ "$(uname -s)" = Darwin ]; then
    # macOS の cc は libSystem を自動でリンクします。
    native_libs=$(printf '%s\n' "$native_libs" | sed -E 's/(^| )-lSystem( |$)/ /')
fi
cc target/hello.o target/debug/libxb_runtime.a $native_libs -o target/hello
./target/hello
```

サンプルの出力は `30` です。

## MCP サーバーのビルド

AI 向けの開発支援 MCP サーバーはコンパイラと独立した Cargo プロジェクトです。通常のビルド・配布版には含めません。ビルドと設定は [MCP サーバーの手順](../tools/xbn-mcp/README.md) を参照してください。
