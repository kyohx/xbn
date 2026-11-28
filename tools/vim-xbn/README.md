# Vim 向け XBN 構文ハイライト

macOS 標準の Vim 9.1（`+syntax`）で、`.xbn` のファイルタイプを自動認識して色分けします。利用時に必要なのは Vim だけです。

## 導入

XBN リポジトリを手元に置き、次のコマンドをリポジトリのルートで実行します。Vim 標準のパッケージ機能から、このディレクトリを読み込ませます。

```sh
mkdir -p ~/.vim/pack/xbn/start
ln -s "$PWD/tools/vim-xbn" ~/.vim/pack/xbn/start/vim-xbn
```

同名のリンクやディレクトリがある場合は、先に内容を確認してください。シンボリックリンク先として使うため、リポジトリを削除・移動せずに残します。

`~/.vimrc` に次の設定を追加し、Vim を再起動します。すでに設定していれば追加は不要です。

```vim
filetype on
syntax on
```

## 認識と色分けの確認

既存ファイルを `vim examples/hello.xbn` で開きます。新規ファイルも `vim new.xbn` で開けます。Vim 内で次を実行し、両方とも `xbn` になることを確認します。

```vim
:set filetype? syntax?
```

色分けされない場合は、`:version` に `+syntax` があることと、`:scriptnames` に `syntax/xbn.vim` が含まれることを確認します。別のファイルタイプを指定済みのバッファーでは、その指定を保ちます。XBN に切り替える場合は `:set filetype=xbn` を実行してください。

予約語、宣言した関数名・型名、呼び出す関数名、組み込み型・関数、標準例外型、リテラル、演算子、コメントを色分けします。`//` は整数除算です。通常文字列、バイト列、補間文字列、複数行文字列を区別し、補間内の式と書式指定も扱います。

色は `highlight default link` で Vim の標準グループへ結び付けます。利用者の配色テーマや既存のグループ設定を保ちます。独自に変更する場合は、たとえば次を `~/.vimrc` に追加します。

```vim
highlight link xbnBuiltin Function
highlight link xbnFormat Special
```

名前解決と型検査は行いません。関数名・型名は、宣言位置や呼び出し位置から判別できる範囲で扱います。言語サーバー、診断、補完、整形、インデント設定、折りたたみ、キーマッピングは提供しません。Neovim と他の Vim バージョンは動作保証の対象外です。

## 削除

導入時に作成したシンボリックリンクを削除し、Vim を再起動します。

```sh
unlink ~/.vim/pack/xbn/start/vim-xbn
```

リポジトリのファイルは残ります。`filetype on` と `syntax on` は、他の言語でも使う Vim 共通の設定です。

## 検証

個人設定を読み込まずに、リポジトリのルートで実行します。失敗時は終了コードが非ゼロになります。

```sh
vim -Nu NONE -n -i NONE -es -S tools/vim-xbn/test/run.vim
```

失敗箇所の表示には `-V1` を追加します。テストは `synID()`・`synIDattr()`・`synstack()` と `assert_*()` で構文グループを検査します。LF・CRLF、日本語、既存サンプル、未完の文字列、長い複数行領域、設定の保持も確認します。

ターミナルで表示を確認する場合は、導入後に次を実行します。

```sh
vim tools/vim-xbn/test/fixtures/highlights.xbn
```

仕様は [XBN 言語仕様](../../docs/XBN-LANGUAGE-SPEC.md)、Vim の仕組みはヘルプの `:help syntax`・`:help new-filetype`・`:help packages` を参照してください。保守・問い合わせ先は [XBN リポジトリ](https://github.com/kyohx/xbn)です。
