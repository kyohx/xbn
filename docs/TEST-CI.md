# XBN のテストと CI

処理系のテスト、標準ライブラリの検証、CI の設定とキャッシュを説明します。コマンドはリポジトリのルートで実行します。コンパイラの準備は [ビルド手順](BUILD.md)を参照してください。

## 処理系のテスト

Linux のテストには、`docker compose` でコンテナを起動できる環境が必要です。

- macOS では `cargo test --workspace --locked` と `sh tests/smoke.sh` を実行します。
- Linux ARM64 では `docker compose run --rm -T test` を実行します。
- Linux x86-64 では `XBN_TEST_ARCH=amd64 docker compose run --rm -T test` を実行します。
- Windows x86-64 では GitHub Actions の Windows CI を手動実行できます。ワークスペースのテストと、`build`、`run`、`test` のスモークテストを実行します。

### ローカルビルドのCI検証

macOS ARM64 と Windows x86-64 のCIは、通常のテストに加え、[ビルド手順](BUILD.md)で案内している `scripts/build-local.py` で生成したバイナリを検証します。

macOS はビルド後に次のコマンドで検証できます。

```sh
sh tests/macos-standalone.sh target/standalone/xbn
```

この検証はバイナリを別ディレクトリへ移し、PATH・SDK・Command Line Tools を参照できない環境で実行します。`--version`、`build`、`run`、`test` と内蔵ランタイムを確認します。Windows でも、次節の PATH を制限する手順で同じコマンド群を検証します。

準備処理と失敗時の動作は `python3 tests/local-build-test.py` で検査します。CIの対象と呼び出し設定は `python3 tests/ci-scripts.py` で検査します。

### Windows の標準ライブラリ検証

[Windows のスモークテスト](../tests/windows-smoke.ps1)は、開発版と内蔵ビルド版で同じ検証を実行します。テスト環境には PowerShell 7 と Python 3.11 以降が必要です。[開発用ビルド](BUILD.md#開発用ビルド)を済ませ、外部リンカを利用できる管理者権限の PowerShell で実行します。権限が不足している場合は、証明書を準備する前に終了します。

```powershell
./tests/windows-smoke.ps1 -Xbn ./target/x86_64-pc-windows-msvc/debug/xbn.exe
```

| 検証項目 | 共用する入力 | Windows の条件 |
| --- | --- | --- |
| ファイル・パス・プロセス | [共通ケース](../tests/fixtures/smoke/m9/files-process-portable.xbn) | 日本語・空白・ドライブ名を確認する |
| 標準入力 | [コンソール](../tests/fixtures/smoke/m9/console.xbn) | LF・CRLF・EOF をバイト列で渡す |
| 数値・書式 | [数値](../tests/fixtures/smoke/m9/numeric-format.xbn) | Linux と同じ出力を期待する |
| 日時・JSON・正規表現 | [共通ケース](../tests/fixtures/smoke/m9/datetime-json-regex.xbn) | ローカル時刻は実行環境から期待値を求める |
| TCP・UDP | [ループバック](../tests/fixtures/smoke/m9/net-loopback.xbn) | OS が割り当てたポートを使う |
| HTTP・TLS | [クライアント](../tests/fixtures/smoke/m9/http-client.xbn) | 一時的な CA で信頼の有無を確認する |

プロセスの検証には Python を絶対パスで指定し、Unix コマンドを使いません。引数の引用符・空文字列、環境変数の未設定・空文字列、標準入出力を確認します。大量の入出力は、標準出力・標準エラーを先に書いてから入力を読む子プロセスで検証します。

日時の期待値は、Python が実行先 OS で求めた同日のローカル時刻と UTC から計算します。実行ログにタイムゾーンを表示し、Windows では子プロセスの `TZ` を解除し、OS のタイムゾーンを使います。OS の設定は変更しません。夏時間の欠落・重複時刻の専用ケースは、既存の Linux 検証で扱います。

HTTP/TLS はローカルの試験サーバーを使います。実行ごとに CA とサーバー証明書を生成し、信頼設定の追加前に TLS の拒否を確認します。その後、CA を `LocalMachine\Root` に一時追加し、TLS の成功とホスト名不一致の拒否を確認します。管理者権限でこのストアを使うのは、`CurrentUser\Root` への追加で発生する確認ダイアログを避けるためです。証明書ストアへの追加はこの CA に限り、成功・失敗のどちらでも削除します。秘密鍵は一時ファイルに保存し、テスト終了時に削除します。

[共通ランナー](../tests/stdlib-smoke.py)は、標準出力・標準エラー・終了コードを比較します。各コマンドの上限は60秒、`xbn test` は180秒、サーバーの起動待ちは10秒です。タイムアウト時は子孫プロセスも終了し、試験サーバーと一時ファイルを片付けます。異常出力・終了コード・タイムアウト・後始末の回帰は、`python tests/stdlib-runner-test.py` で検証できます。

[Windows ランナー](../tests/windows-smoke.py)は、証明書の生成・追加・削除を別プロセスで実行します。生成の上限は30秒、追加と削除は各15秒です。追加処理が途中でタイムアウトした場合も、別プロセスで同じ CA の削除を実行します。各工程の開始と終了をログに出し、Windows CI にはスモークテスト全体の上限も各6分で設定しています。

内蔵ビルド版を開発ツールなしで検証する場合は、PATH を制限する前に Python の絶対パスを取得し、`-Python` に渡します。Windows CI はこの条件で同じテストを実行します。CI の実行には事前承認が必要です。

```powershell
$python = ./tests/resolve-python.ps1
$env:Path = "$env:SystemRoot\System32;$env:SystemRoot"
Remove-Item Env:LIB, Env:LIBPATH, Env:XBN_RUNTIME -ErrorAction SilentlyContinue
./tests/windows-smoke.ps1 -Xbn ./target/standalone/xbn.exe -Python $python
```

### CI のキャッシュ

[Linux CI](../.github/workflows/ci.yml)、[macOS CI](../.github/workflows/macos.yml)、[Windows CI](../.github/workflows/windows.yml)は、依存パッケージと sccache、スモーク用の release ビルドを別々に保存します。対象は Linux ARM64 / x86-64、macOS ARM64、Windows x86-64 です。通常版のビルド先は、ワークスペースのテストや内蔵版のビルド先から分離します。内蔵版の Cargo 成果物とビルド入力も、専用のキャッシュに保存します。

復元条件には OS、CPU、Rust ツールチェーン設定、Cargo プロファイルを含めます。Linux は Docker イメージの識別子と Compose 設定も使います。macOS と Windows は release プロファイルと `track-allocations` feature、ビルド引数に影響する環境変数も含めます。sccache の版には、両ワークフローの `SCCACHE_VERSION` を使います。保存キーの末尾にコミット識別子を付け、同じコミットでは完全一致、変更後は共通の接頭辞で復元します。

macOS はランナーイメージの版、Rust コンパイラの識別情報、SDK のビルド番号、Clang の版、配置先の最低 OS バージョンを条件に加えます。Windows はランナーイメージの版、Rust コンパイラの識別情報、MSVC ツールセット、MinGW-w64 GCC、LLD の版を使います。macOS と Windows では、これらの条件を省いた接頭辞への復元は行いません。

内蔵版は CI 専用の `XBN_STANDALONE_TARGET_DIR` でビルドします。ホスト側のビルド用依存物は、使用するプロファイルごとに保存します。Linux と macOS は `release` と `distribution-runtime`、Windows は `release` が対象です。次のターゲット用成果物も保存します。通常版とワークスペースの成果物は混在させません。

| OS | コンパイラ | ランタイム |
| --- | --- | --- |
| Linux | GNU ターゲットの release | musl ターゲットの distribution-runtime |
| macOS | release | distribution-runtime |
| Windows | MSVC ターゲットの release | GNU ターゲットの release |

`source` に Git 管理下のソースのコピーを保持します。`standalone-inputs` には、macOS と Windows の内蔵データ、Linux の結合済みランタイムを保持します。デバッグ用の成果物と、`standalone` 配下の出力・一時ファイルは保存対象から外します。

内蔵版の復元条件には、OS ごとの環境条件に加え、ビルド・パッケージ作成・入力同期のスクリプトの内容を使います。ターゲット、プロファイル、features、Linux の LTO 設定、Windows の CRT 設定を変更すると、内蔵版のキーが変わります。Rust の引数、SDK、ネイティブコンパイラ、リンカに影響する環境変数も区別します。対象のスクリプトと変数は [キー生成処理](../scripts/ci-cache.py)を参照してください。

ソース、パッケージのバージョン、依存一覧、テストスクリプトの変更後も、互換性のある過去のキャッシュを探します。復元後は必ず Cargo でビルドし、ワークスペース、スモーク、配布版を検証します。Cargo と sccache が入力とビルド引数の変更を判定します。Linux は移行前の旧形式の接頭辞も検索します。

Linux と macOS は `scripts/build-cached-standalone.py` でソースを同期します。Windows は `scripts/build-cached-windows.py` を使います。内容の比較には共通の `scripts/build_cache.py` を使います。同じ内容ならコピーを更新せず、削除されたファイルはコピーからも削除します。Git 管理外のファイルは使いません。チェックアウト先のソースと更新時刻は変更しません。

Linux はホストで `git ls-files --cached -z` の一覧を作り、コンテナに読み取り専用で渡します。配布用の入力と成果物には専用ボリュームを使います。ワークスペーステストは従来どおり、読み取り専用の `/source` から使い捨ての `/work` へコピーします。

macOS は毎回、現在の SDK でリンク用プローブとライブラリのスタブを生成します。リンカ、LLVM、ランタイム、スタブから内蔵データを再生成し、内容が異なる場合だけ固定パスの `standalone-inputs/data` を更新します。Cargo のビルドスクリプトは、このファイルの変更を追跡します。署名と署名の検証も毎回実行します。

Windows は現在のリンカと GNU ランタイムから内蔵データを確認します。入力元のサイズや更新時刻が同じでも内容を照合し、異なる場合だけ `standalone-inputs` を更新します。macOS と Windows は、内蔵データのパスを固定することで一時パスの変化による再ビルドを避けます。ソースや内蔵データが変わった場合は、新しい更新時刻で書き込み、Cargo に再ビルドさせます。

Linux は Cargo で GNU コンパイラと musl ランタイムを確認します。起動コードとランタイムの結合結果は、入力と出力の SHA-256 が保存時と一致する場合だけ再利用します。入力には生成スクリプト、起動コード、ランタイム、Rust コンパイラとその共有ライブラリ、ターゲットの標準ライブラリ、リンカ、strip、生成引数を含めます。ELF 末尾へのデータ追加は毎回実行し、現在の外部ツールとライブラリを使います。Cargo と生成処理は、個別に所要時間を記録します。

同一リポジトリでキャッシュ保存を有効にした実行が成功すると、ブランチ・タグ・PR の参照ごとに、OS・CPU・保存対象が同じ今回のキャッシュと直近の別世代を残します。アップロードを一覧で確認できない場合、その対象の世代を削除しません。閉じた PR の Linux キャッシュも削除します。macOS と Windows の整理は、実行した OS・CPU・保存対象に限定します。sccache のローカル容量は 1 GiB に制限します。保存数を抑えても、リポジトリ全体の容量制限による削除は発生し得ます。

フォークからの PR に対する Linux CI は復元のみ行います。キャッシュの保存と削除は行いません。macOS CI と Windows CI は手動実行とリリースワークフローからの呼び出しに対応します。リリース時は `main` などの互換キャッシュから Rust 依存・sccache、スモーク、内蔵版のビルド入力と成果物を復元します。タグ用のキャッシュは保存せず、既存のキャッシュも整理しません。Windows の MSYS2 は復元と保存を切り離せないため、リリース時はパッケージキャッシュを使いません。手動 CI の設定は変わりません。

キャッシュなしで比較する場合は、対象 OS のワークフローを手動実行し、`restore-cache` を無効にします。この実行では復元・保存・削除を行いません。有効にした手動実行では、通常どおりキャッシュを利用します。各 OS の `standalone-cache` は内蔵版キャッシュだけを切り替える入力で、既定値は有効です。無効時は内蔵版キャッシュの復元・保存・削除を行いません。`restore-cache=false` の場合は、この入力に関係なく全キャッシュの復元・保存・削除を無効にします。macOS CI と Windows CI の起動には、費用を伴うため事前承認が必要です。

実行結果のサマリーには、完全一致の `exact`、接頭辞で復元した `prefix`、復元できなかった `cold` を表示します。これらはアーカイブの復元結果であり、sccache のヒット数・ミス数とは別です。保存キー、復元したキー、処理別の秒数、保存件数、容量も記録します。内蔵版は `Standalone cache` に復元結果を表示し、無効時は `disabled` と表示します。復元・保存にかかった時間はジョブの各ステップで確認してください。

世代整理のログには、処理前後の保存一覧と削除理由を出力します。削除、復元失敗、コンパイル結果の再利用失敗を分けて調べるときに使います。記録や整理に失敗した場合は警告を出し、テスト自体の成否は変えません。補助スクリプトとその回帰テストには Python 3.11 以降が必要です。

キー生成、復元結果の分類、世代整理、OS・CPU 間の分離、計測失敗時の終了コードは `python3 tests/ci-scripts.py` で確認できます。ワークフローのキャッシュ条件とビルド・検証の設定も検査します。GitHub Actions との連携は、承認した代表構成で確認します。キャッシュが不足する場合の復元確認は、次回の通常実行で補います。

#### 内蔵版キャッシュの効果を比較する

通常運用で内蔵版キャッシュを使う場合は、転送を含む総時間が短縮するかを先に確認します。

測定前に比較回数と判定基準を決めます。同じコミットと実行環境で、次の順に対象 OS の CI を実行します。macOS と Windows は、事前に承認を得た範囲で実行します。

| 実行 | restore-cache | standalone-cache | 目的 |
| --- | --- | --- | --- |
| 準備 | true | true | 比較に使うキャッシュを保存する |
| 比較元 | true | false | 既存キャッシュだけを使う |
| 比較先 | true | true | 内蔵版キャッシュも使う |

比較元と比較先で、ランナーイメージ、Rust、ネイティブツールの版を揃えます。Linux は Docker イメージ、macOS は SDK と最低対応 OS、Windows は MSVC・MinGW-w64・LLD の版も確認します。Rust・sccacheと通常版キャッシュについて、復元キーが同じであることを確認します。環境や復元キーが異なる結果は、内蔵版キャッシュだけの効果として扱いません。

実行結果のサマリーと各ジョブのステップで、内蔵版の復元・ビルド・保存の時間、キャッシュ容量、ジョブ全体の時間を比較します。完全一致で保存を省略した場合は、その時間を0として区別します。準備時の保存時間と、最初にキャッシュがなかった場合の結果も併記します。

変更なしの再実行と、後続コミットで接頭辞による復元と保存を行う場合を分けて比較します。どちらも同一条件で複数回測り、総時間の中央値が無効時を下回ることを確認します。後続コミットの既存キャッシュは先に準備し、比較元と比較先で同じキーを復元します。再測定のための削除は、その測定で作成した内蔵版の保存先に限定します。

各実行の時間とばらつき、復元・保存の転送時間と容量を記録します。対象工程の短縮と、それ以外の工程の変動を分けて評価します。Cargo のログで再ビルドの有無も確認します。Linux ARM64・x86-64 と macOS ARM64 の各構成で、転送を含むジョブ全体の短縮を確認します。

`python3 tests/ci-scripts.py` は内蔵版の復元条件、保存先、世代整理、無効化を検査します。`python3 tests/standalone-cache-test.py` は実際のCargoで、新しいチェックアウトから復元した成果物を再利用できることを確認します。ソースや内蔵データのサイズと更新時刻を維持して内容を変えた場合の再ビルド、ソースの追加と削除、ビルド引数の変更も検証します。macOS では、固定パスの内蔵データの変更を、実際のビルドスクリプトと Mach-O リンカでも検証します。
