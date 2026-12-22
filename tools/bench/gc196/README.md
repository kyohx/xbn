# 循環回収の性能測定

同じ入力のネイティブ実行ファイルで、参照カウントだけの版（base）と循環回収を追加した版（head）を比べます。小さい入力は初回の費用、大きい入力は同じ操作を繰り返す費用を見るためのものです。

## 準備

同じ CPU、OS、Rust ツールチェーンで、両方の版のコンパイラとランタイムを作ります。測定対象は生成したプログラムです。コンパイラのビルド時間やリンク時間は含めません。

各チェックアウトで次を実行します。両方で同じリンカとビルド設定を使ってください。通常の測定にはカウンターを含めず、配布用ランタイムと同じプロファイルを指定します。

```sh
cargo build --locked --release -p xbn
cargo build --locked --profile distribution-runtime -p xb-runtime
```

head 側のリポジトリで実行ファイルを用意します。以下は Linux GNU または macOS 用です。オブジェクトをシステムリンカでリンクするため、Linux 配布物の musl 静的リンクとは区別します。

```sh
base=/path/to/base
head=$PWD
src=$head/tools/bench/gc196
out=$(mktemp -d)
link_program() {
  case "$(uname -s)" in
    Linux) cc "$1" "$2" -Wl,--gc-sections -lgcc_s -lutil -lrt -lpthread -lm -ldl -lc -o "$3" ;;
    Darwin) cc "$1" "$2" -framework Security -framework CoreFoundation -liconv -o "$3" ;;
    *) return 1 ;;
  esac
}
for rev in base head; do
  if test "$rev" = base; then tree=$base; else tree=$head; fi
  "$tree/target/release/xbn" build --emit=obj "$src/workloads.xbn" -o "$out/$rev.o"
  link_program "$out/$rev.o" "$tree/target/distribution-runtime/libxb_runtime.a" "$out/$rev"
done
"$head/target/release/xbn" build --emit=obj "$src/drain.xbn" -o "$out/drain.o"
lib="$head/target/distribution-runtime/libxb_runtime.a"
link_program "$out/drain.o" "$lib" "$out/manual"

cargo build --locked --profile distribution-runtime -p xb-runtime --features gc-metrics
link_program "$out/head.o" "$lib" "$out/metrics"
link_program "$out/drain.o" "$lib" "$out/manual-metrics"
```

## 測定

他のビルドやベンチマークを止め、次を実行します。変更前後を各2回ウォームアップし、各11回の順序を base → head、head → base と交互に変えます。結果の照合に失敗した回は採用しません。

```sh
cc -O2 "$src/meter.c" -o "$out/meter"
python3 "$src/measure.py" --meter "$out/meter" --base "$out/base" --head "$out/head" \
  --manual "$out/manual" --metrics "$out/metrics" --manual-metrics "$out/manual-metrics" \
  > "$out/results.jsonl"
```

`scalar` は整数の合計、`array` は整数配列の作成・集計、`dict` は配列を値に持つ辞書の作成・検索、`stream` はストリームの全件消費です。`orders` は注文 JSON を構造体に読み、金額を集計します。`cycles` は短命な循環を繰り返し作ります。両方の版で同じソースを使い、手動回収は呼びません。結果の値が同じでも、base ではプロセスの終了まで循環が残ります。

通常の出力には処理本体の時間、起動を含む経過時間、プロセス全体の CPU 時間、最大 RSS が含まれます。時間はナノ秒、RSS はバイトです。小さな C プログラムから対象を起動し、Python の起動時メモリが子プロセスの最大 RSS を覆うのを避けます。個々の実測値と最小値・中央値・最大値を残します。数十ナノ秒の差や、差より大きなばらつきは改善・劣化の根拠にしません。

`manual` は同じ配列を指す構造体を格納し、外部参照を外してから保留作業を進めます。回収 API は base にないため、head だけで測ります。手動の呼び出し回数、0件だった回数、手動で回収した個数、呼び出しの最長時間、保留作業がなくなるまでの時間を記録します。自動回収が先に進むこともあります。手動の戻り値の総和は、自動回収の個数を含みません。

`instrumented` は別の実行で得たランタイムのカウンターです。登録と重複抑止の合計に対する重複の割合、取り出した候補に対する失効の割合を区別します。母数が0なら割合は算出しません。訪問ノード数、検査スロット数、回収を進めた回数、最大作業単位、最長停止時間を確認します。計測コード自体の負担があるため、この実行の時間を通常版の性能としては使いません。
