# XBN のサンプル

特記のないコマンドはリポジトリのルートディレクトリで実行します。

## 基本文法とアルゴリズム

- [カウントダウン](countdown.xbn)は、3、2、1 の順に表示し、各数字の後で 1 秒待ってから「スタート！」と表示します。
- [整数の足し算](hello.xbn)は、10と20を足す最小例です。`xbn run examples/hello.xbn` は `30` と表示します。
- [モジュールの取り込み](imports.xbn)は、修飾名、個別の公開名、ワイルドカードを使い分けます。
- [送料込みの合計](nested-fee.xbn)は、関数内関数が呼び出し時の送料を使う例です。`xbn run examples/nested-fee.xbn` は `1200` と表示します。
- [複数の条件分岐](elseif.xbn)は、点数に応じた評価を選びます。`xbn run examples/elseif.xbn` は `B` と表示します。
- [反復の継続](continue.xbn)は、条件に合う反復を飛ばします。`xbn run examples/continue.xbn` は `1` と `3` を1行ずつ表示します。
- [明るさの調整](brightness.xbn)は、`math.clamp` で明るさを 0〜100 に収めます。`xbn run examples/brightness.xbn` は `0 95 100` と表示します。
- [得点の並べ替え](rank-scores.xbn)は、元の記録を残したまま得点を高い順に並べ、満点の有無を調べます。
- [挿入ソート](insertion-sort.xbn)は、負数や重複を含む整数の配列を昇順に並べ替えます。`xbn run examples/insertion-sort.xbn` で結果を表示します。
- [エラトステネスのふるい](sieve.xbn)は、倍数を除いて素数を数えます。個数と計算時間をナノ秒で表示します。
- [フィボナッチ数](fibonacci.xbn)は再帰で計算し、計算時間をナノ秒で表示します。`xbn run examples/fibonacci.xbn -- 10` のように0〜47の整数を指定します。
- [ハイ＆ロー](high-low.xbn)は、上か下かのヒントを頼りに、1〜100の隠された数字を当てます。`xbn run examples/high-low.xbn` で遊べます。

## 構造体とインターフェース

- [商品の価格](product.xbn)は、生成時に価格を検査し、非公開フィールドの値をプロパティで返します。
- [売上の集計](receiver-totals.xbn)は、部門別の合計を `add` で更新します。金額と更新回数を別々に書き換えられないよう、読み取りにはプロパティを使います。
- [計測値の記録](readings.xbn)は、整数の温度と文字列の状態を同じメソッドで更新します。
- [ラベルの印字](shipping-labels.xbn)は、商品と荷物に同じ関数を使い、それぞれの商品名と宛先を表示します。
- [整数のカウンター](generic-sink.xbn)は、型引数付きの契約を使って整数を受け取ります。7、8、0を順に表示します。
- [共有カウンター](shared-counter.xbn)は、値型のコピーと共有参照型の代入で更新の見え方が変わる例です。
- [ゲートを閉じる](closeable.xbn)は、ゲートを閉じる前後の状態を `false`、`true` の順に表示します。
- [ログファイルの後始末](logged-file.xbn)は、`log.txt` に `hello` を書き、ファイルを閉じたことを表示します。既存のファイルを上書きしないよう、空のディレクトリで実行してください。
- [循環参照の回収](gc-cycle.xbn)は、v0.2 の `gc` を使います。`xbn run examples/gc-cycle.xbn` は保留作業を終え、`false 0` と表示します。

## スレッドとチャネル

- [並列計算](thread-squares.xbn)は、二つのワーカーに計算を任せ、終了結果の合計 `25` を表示します。
- [配列のコピー](thread-copy.xbn)は、ワーカーの更新が元の配列に影響しないことを示します。出力は `10 20` です。
- [型付きチャネル](thread-channel.xbn)は、送信端点をワーカーに渡し、受信端点から `10`、`20`、`done` を1行ずつ表示します。

`xbn run examples/thread-squares.xbn` のように実行します。通信相手が終了し、最後の送信権限が消失すると、空のチャネルからの受信で `EOFError` が発生します。待ち合わせと送受信の詳しい規則は [thread モジュール](../docs/XBN-STANDARD-LIBRARY.md#217-thread--独立スレッドと型付きチャネル) を参照してください。

## 複数の処理を組み合わせる例

- [検索 URL の組み立て](url-query.xbn)は、空白や `&` を含む検索語をクエリの値として渡します。
- [バイナリの添付データ](base64-attachment.xbn)は、3バイトを Base64 文字列に変換し、元のサイズに戻ることを確かめます。

- [注文番号の抽出と置換](order-numbers.xbn)は、メモから注文番号を取り出し、共有用の文章では番号を伏せます。

- [売上ファイルの集計](sales-file.xbn)は、UTF-8 の売上明細を1行ずつ読みます。`sales.txt` に `100` と `250` を別々の行に書いて `xbn run examples/sales-file.xbn -- sales.txt` を実行すると、`350` と表示します。
- [商品タグの整形](item-tags.xbn)は、カンマ区切りの文字列を分割し、各タグの前後の空白を除きます。`xbn run examples/item-tags.xbn` の出力は `文具 / ノート / A5` です。
- [チンチロリン](ccr.xbn)は、サイコロ3個で役を作ってコンピューターと対戦します。各ラウンド後にスコアを表示します。`xbn run examples/ccr.xbn -- 10` で遊べます。
- [気象庁の天気予報 CLI](weather.xbn)は、指定した地域の天気予報を取得します。`xbn run examples/weather.xbn -- 130000` は東京都の例です。
- [TCP チャット](tcp-chat.xbn)は、同じ PC の端末2つで交互にメッセージを送れます。

### 処理の分け方

- チンチロリンでは、出目だけで決まる役を関数 `judge_roll` で求めます。`Score.record` は両者の点数を比べて戦績を更新し、勝敗を返します。`main` が勝敗に応じたメッセージを表示します。
- 天気予報では、`fetch_forecast` が気象庁の応答を構造体に変換します。`print_forecast` は構造体を受け取るので、通信せずに表示処理を試せます。
- TCP チャットでは、接続を開いた場所に `with` を置きます。`chat` は渡された接続でメッセージを送受信し、接続は閉じません。

## 実行手順

### エラトステネスのふるいの実行

整数ごとに1バイト使います。100まで調べるには、101バイトのゼロ埋めファイルを作り、引数に渡します。

```sh
flags=$(mktemp)
dd if=/dev/zero of="$flags" bs=101 count=1
xbn run examples/sieve.xbn -- "$flags"
rm "$flags"
```

出力の最初の数値は素数の個数 `25` です。続く数値は、ファイルの読み込みを除いた計算時間です。

### TCP チャットの詳細

- チャットは片方の端末で `xbn run examples/tcp-chat.xbn -- server` を実行します。
- 接続待ちの表示が出たら、もう片方で `xbn run examples/tcp-chat.xbn -- client` を実行します。
- 接続側から送信し、`/quit` で終了します。既定のポートは `8765` です。
- ポートを変更する場合は両方のコマンドの末尾に同じ番号を指定します。
