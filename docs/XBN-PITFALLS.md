# XBNでつまずきやすい点

Python や JavaScript などでコードを書いたことがある人向けに、XBN で間違えやすい点を紹介します。各コード例は単独で試せます。

## xbnコードを実行する

example.xbn を実行ファイルを生成しないでそのまま実行する場合

```sh
xbn run example.xbn
```

`xbn check example.xbn` で文法エラー等の診断を確認できます。

## `if` の条件は真偽値にする

Python の `if n:` は整数の `0` を偽、それ以外を真とみなします。XBN は整数を真偽値に変換しません。

```basic
func main()
    let n = 3
    if n then
        print(n)
    endif
endfunc
```

診断は、条件に必要な型が `bool` で、実際の型が `int` だと示します。ゼロ以外を選ぶなら `n != 0` と書きます。

```basic
func main()
    let n = 3
    if n != 0 then
        print(n)
    endif
endfunc
```

```text
3
```

## `/` と `//` を使い分ける

XBN の `/` は整数同士でも浮動小数点数を返します。`//` は整数の商をゼロ方向に丸めます。Python の `-7 // 3` は `-3` ですが、XBN では `-2` です。

```basic
func main()
    print(5 / 2)
    print(-7 // 3)
endfunc
```

```text
2.5
-2
```

## 行コメントは `'` で始める

JavaScript の `//` は行コメントですが、XBN では整数除算です。コメントを書きたいときは `'` を使います。

```basic
func main()
    print(7 // 3) ' 整数の商を表示する
endfunc
```

```text
2
```

## `for ... to` は終端を含む

Python の `range(1, 3)` は `3` を含みません。XBN の `for i = 1 to 3` は `3` まで反復します。

```basic
func main()
    for i = 1 to 3
        print(i)
    next
endfunc
```

```text
1
2
3
```

## 関数内関数は呼び出した時点の値を読む

次の `with_fee()` は宣言時の送料 100 円ではなく、呼び出し時の送料 200 円を使います。

```basic
func main()
    let price = 1000
    let fee = 100
    func with_fee() -> int
        return price + fee
    endfunc
    fee = 200
    print(with_fee())
endfunc
```

出力は `1200` です。`let f = with_fee` のように関数自体を取り出すことはできません。コールバックとして渡す処理はトップレベルの関数にします。

ほかの制約は[言語仕様の関数内関数](XBN-LANGUAGE-SPEC.md#関数内関数)を参照してください。

## 構造体をコピーしても配列は共有する

Python の `b = a` は同じオブジェクトに別の名前を付けます。XBN の構造体は代入でフィールドをコピーします。ただし、配列フィールドが指す配列は共有したままです。

次の例では、`b.count` を変更しても `a.count` は変わりません。一方、`b.items[0]` の変更は `a.items[0]` にも反映されます。

```basic
struct Box
    count: int
    items: int[]
endstruct

func main()
    let a = Box(1, [10, 20])
    let b = a
    b.count = 2
    b.items[0] = 99
    print(a.count, b.count)
    print(a.items[0], b.items[0])

    b.items = copy(a.items)
    b.items[0] = 42
    print(a.items[0], b.items[0])
endfunc
```

```text
1 2
99 99
99 42
```

この例のように一次元の数値配列を別々に更新したいときは `copy()` で複製します。`copy()` は浅いコピーです。入れ子の配列では外側だけを複製し、内側は共有します。

## 同じメソッドでも、渡せる値は受け手の型で決まる

[計測値のサンプル](../examples/readings.xbn)では、`Reading[T]` が最新の値を1つ保持します。`Reading[int]` の `update(21)` は整数を保存します。`update("21")` はコンパイルエラーです。文字列を保存するには `Reading[str]` を使います。

## 同じメソッドを持っていても、同じ契約を実装したことにはならない

[ラベルの印字](../examples/shipping-labels.xbn)では、`print_label` は `Labeled` を実装した商品と荷物を受け取ります。

```sh
xbn run examples/shipping-labels.xbn
```

```text
商品: 本
宛先: 東京
```

試しに `struct Parcel implements Labeled` を `struct Parcel` に変えてください。`label()` は残っていますが、`print_label(Parcel("東京"))` はコンパイルエラーになります。`implements Labeled` を戻すと、商品と荷物に同じ印字処理を使えます。

## 型引数が異なる契約は別物

[カウンターの例](../examples/generic-sink.xbn)では、整数を受け取る `Sink[int]` を実装しています。`put_one(counter, 7)` は整数を渡せますが、`put_one(counter, "7")` はコンパイルエラーです。文字列を渡すには `Sink[str]` を実装する型が必要です。

```sh
xbn run examples/generic-sink.xbn
```

```text
7
8
0
```

契約側の引数名は `value`、実装側の引数名は `n` です。制約を通した呼び出しでは `sink.put(value=7)` と書きます。具体型への直接呼び出しでは `counter.put(n=7)` と書きます。最後の出力が0なのは、構造体を関数へ値渡ししているためです。

## `with` で後始末をするのは右辺の管理対象

[ログファイルの例](../examples/logged-file.xbn)では、`with file = log` の中で `files.write(file, b"hello")` と書きます。`file` は書き込み用のファイルで、後始末の担当は `log` です。ブロックを抜けると `log.exit()` がファイルを閉じ、ファイル名を表示します。

例を空のディレクトリで実行すると、`log.txt` に `hello` を書き、次の2行を表示します。

```text
closed: log.txt
true
```

構文や型の詳細は [言語仕様](XBN-LANGUAGE-SPEC.md)を参照してください。
