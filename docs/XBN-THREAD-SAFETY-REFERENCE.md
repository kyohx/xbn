# 標準APIのスレッド安全性

公開APIをワーカーから利用できるかをまとめる。関数の引数・戻り値の詳細は[ライブラリリファレンス](XBN-LIBRARY-REFERENCE.md)を参照する。

## 判定の見方

- **利用可**：ワーカーから呼べる。型検査や各APIの動作規則は従来どおり適用する。
- **条件付き**：利用できるが、下記の条件を満たす必要がある。静的に確認できない呼出先や転送禁止型はコンパイル時に拒否する。
- **mainのみ**：ワーカーからは直接・間接ともに呼べない。

利用可否は、値を別スレッドへ転送できるかとは異なる。標準のファイルや通常のソケットは同じスレッド内で利用できる。別スレッドへ渡せるソケットは `net.SharedTcpStream` に限り、開始時の引数として共有できる。外部資源の競合は利用者が管理する。

## 標準モジュールの関数

次の表はABIに登録された全156署名を列挙する。引数型の順序と戻り値型を示す。ABIの宣言と表の一致は単体テストで確認する。名前付き引数の名前はリファレンス本文を参照する。

<!-- abi-functions-begin -->

### `string`

文字列と配列は呼出元のヒープに属する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `string.len` | `str` | `int` | 利用可 |
| `string.bytelen` | `str` | `int` | 利用可 |
| `string.charat` | `str, int` | `str` | 利用可 |
| `string.substr` | `str, int, int` | `str` | 利用可 |
| `string.split` | `str, str` | `str[]` | 利用可 |
| `string.join` | `str[], str` | `str` | 利用可 |
| `string.trim` | `str` | `str` | 利用可 |
| `string.replace` | `str, str, str` | `str` | 利用可 |
| `string.find` | `str, str` | `int?` | 利用可 |
| `string.starts_with` | `str, str` | `bool` | 利用可 |
| `string.ends_with` | `str, str` | `bool` | 利用可 |
| `string.upper` | `str` | `str` | 利用可 |
| `string.lower` | `str` | `str` | 利用可 |

### `http`

各通信で独立したAgentを作る。HTTP相手やOSのDNS・証明書・proxyは外部資源である。`request_options` のheadersは自スレッドの辞書を保持する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `http.request_options` | `()` | `http.Options` | 利用可 |
| `http.request_options` | `float` | `http.Options` | 利用可 |
| `http.request_options` | `float, dict[str,str]` | `http.Options` | 利用可 |
| `http.get` | `str` | `http.Response` | 条件付き |
| `http.get` | `str, http.Options` | `http.Response` | 条件付き |
| `http.delete` | `str` | `http.Response` | 条件付き |
| `http.delete` | `str, http.Options` | `http.Response` | 条件付き |
| `http.post` | `str, str` | `http.Response` | 条件付き |
| `http.post` | `str, bytes` | `http.Response` | 条件付き |
| `http.post` | `str, str, http.Options` | `http.Response` | 条件付き |
| `http.post` | `str, bytes, http.Options` | `http.Response` | 条件付き |
| `http.put` | `str, str` | `http.Response` | 条件付き |
| `http.put` | `str, bytes` | `http.Response` | 条件付き |
| `http.put` | `str, str, http.Options` | `http.Response` | 条件付き |
| `http.put` | `str, bytes, http.Options` | `http.Response` | 条件付き |
| `http.patch` | `str, str` | `http.Response` | 条件付き |
| `http.patch` | `str, bytes` | `http.Response` | 条件付き |
| `http.patch` | `str, str, http.Options` | `http.Response` | 条件付き |
| `http.patch` | `str, bytes, http.Options` | `http.Response` | 条件付き |

### `regex`

ローカルのRegexと文字列を使用する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `regex.compile` | `str` | `regex.Regex` | 利用可 |
| `regex.is_match` | `str, str` | `bool` | 利用可 |
| `regex.is_match` | `regex.Regex, str` | `bool` | 利用可 |
| `regex.find` | `str, str` | `str?` | 利用可 |
| `regex.find` | `regex.Regex, str` | `str?` | 利用可 |
| `regex.find_all` | `str, str` | `str[]` | 利用可 |
| `regex.find_all` | `regex.Regex, str` | `str[]` | 利用可 |
| `regex.replace` | `str, str, str` | `str` | 利用可 |
| `regex.replace` | `regex.Regex, str, str` | `str` | 利用可 |
| `regex.split` | `str, str` | `str[]` | 利用可 |
| `regex.split` | `regex.Regex, str` | `str[]` | 利用可 |

### `json`

JSONの生成・変更は自スレッドのヒープに作用する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `json.parse` | `str` | `json.Json` | 利用可 |
| `json.stringify` | `json.Json` | `str` | 利用可 |
| `json.null` | `()` | `json.Json` | 利用可 |
| `json.bool` | `bool` | `json.Json` | 利用可 |
| `json.number` | `int` | `json.Json` | 利用可 |
| `json.number` | `float` | `json.Json` | 利用可 |
| `json.string` | `str` | `json.Json` | 利用可 |
| `json.array` | `()` | `json.Json` | 利用可 |
| `json.object` | `()` | `json.Json` | 利用可 |
| `json.as_int` | `json.Json` | `int` | 利用可 |
| `json.as_float` | `json.Json` | `float` | 利用可 |
| `json.as_string` | `json.Json` | `str` | 利用可 |
| `json.as_bool` | `json.Json` | `bool` | 利用可 |
| `json.set` | `json.Json, int, json.Json` | `void` | 利用可 |
| `json.set` | `json.Json, str, json.Json` | `void` | 利用可 |
| `json.append` | `json.Json, json.Json` | `void` | 利用可 |

### `datetime`

時刻値は独立している。OS時刻とタイムゾーン設定は外部の状態を参照する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `datetime.now` | `()` | `datetime.DateTime` | 利用可 |
| `datetime.date` | `datetime.DateTime` | `datetime.Date` | 利用可 |
| `datetime.date` | `datetime.DateTime, datetime.Zone` | `datetime.Date` | 利用可 |
| `datetime.date` | `int, int, int` | `datetime.Date` | 利用可 |
| `datetime.time` | `int, int, int` | `datetime.Time` | 利用可 |
| `datetime.datetime` | `int, int, int, int, int, int` | `datetime.DateTime` | 利用可 |
| `datetime.datetime` | `int, int, int, int, int, int, datetime.Zone` | `datetime.DateTime` | 利用可 |
| `datetime.format` | `datetime.DateTime, str` | `str` | 利用可 |
| `datetime.format` | `datetime.DateTime, str, datetime.Zone` | `str` | 利用可 |
| `datetime.parse_rfc3339` | `str` | `datetime.DateTime` | 利用可 |
| `datetime.format_rfc3339` | `datetime.DateTime` | `str` | 利用可 |
| `datetime.days` | `int` | `datetime.Duration` | 利用可 |
| `datetime.hours` | `int` | `datetime.Duration` | 利用可 |
| `datetime.seconds` | `float` | `datetime.Duration` | 利用可 |
| `datetime.total_seconds` | `datetime.Duration` | `float` | 利用可 |

### `math`

数値演算に共有状態はない。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `math.floor` | `float` | `float` | 利用可 |
| `math.ceil` | `float` | `float` | 利用可 |
| `math.round` | `float` | `float` | 利用可 |
| `math.abs` | `int` | `int` | 利用可 |
| `math.abs` | `float` | `float` | 利用可 |
| `math.sqrt` | `float` | `float` | 利用可 |
| `math.sin` | `float` | `float` | 利用可 |
| `math.cos` | `float` | `float` | 利用可 |
| `math.tan` | `float` | `float` | 利用可 |
| `math.log` | `float` | `float` | 利用可 |
| `math.log10` | `float` | `float` | 利用可 |
| `math.exp` | `float` | `float` | 利用可 |
| `math.pow` | `float, float` | `float` | 利用可 |
| `math.atan2` | `float, float` | `float` | 利用可 |
| `math.min` | `int, int` | `int` | 利用可 |
| `math.min` | `float, float` | `float` | 利用可 |
| `math.max` | `int, int` | `int` | 利用可 |
| `math.max` | `float, float` | `float` | 利用可 |
| `math.clamp` | `int, int, int` | `int` | 利用可 |
| `math.clamp` | `float, float, float` | `float` | 利用可 |

### `random`

乱数状態はスレッドごとに管理する。`seed` は呼出元だけに作用する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `random.seed` | `int` | `void` | 利用可 |
| `random.int` | `int, int` | `int` | 利用可 |
| `random.float` | `()` | `float` | 利用可 |

### `gc`

自スレッドのヒープ・作業フラグだけを扱う。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `gc.collect` | `()` | `int` | 利用可 |
| `gc.pending` | `()` | `bool` | 利用可 |

### `system`

`os` は不変値、`monotonic_ns` はメインの起動時点と共通の起点、`sleep` は呼出元の休止である。`run` は呼出元の環境を子プロセスへ反映する。子プロセスが利用する外部資源の競合は利用者が管理する。`exit` はmainのみ。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `system.exit` | `int` | `void` | mainのみ |
| `system.exit` | `int, bool` | `void` | mainのみ |
| `system.os` | `()` | `str` | 利用可 |
| `system.monotonic_ns` | `()` | `int` | 利用可 |
| `system.sleep` | `float` | `void` | 利用可 |
| `system.run` | `str, str[]` | `system.ProcessResult` | 条件付き |
| `system.run` | `str, str[], bytes` | `system.ProcessResult` | 条件付き |

### `env`

開始時の環境を親から複製し、その後の変更は自スレッドに限る。起動引数は共通の読み取り専用情報。OS環境を書き換えない。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `env.get` | `str` | `str?` | 利用可 |
| `env.set` | `str, str` | `void` | 利用可 |
| `env.unset` | `str` | `void` | 利用可 |
| `env.args` | `()` | `str[]` | 利用可 |

### `path`

パス文字列をローカルで処理する。作業ディレクトリは変更しない。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `path.join` | `str, str` | `str` | 利用可 |
| `path.basename` | `str` | `str` | 利用可 |
| `path.dirname` | `str` | `str` | 利用可 |
| `path.extension` | `str` | `str?` | 利用可 |
| `path.is_absolute` | `str` | `bool` | 利用可 |

### `files`

ハンドルや遅延streamは呼出元が生成したものだけを利用できる。同じパスの読み書き、削除、名前変更などの競合は利用者が管理する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `files.read_text` | `str` | `str` | 条件付き |
| `files.write_text` | `str, str` | `void` | 条件付き |
| `files.read_bytes` | `str` | `bytes` | 条件付き |
| `files.write_bytes` | `str, bytes` | `void` | 条件付き |
| `files.open` | `str, str` | `files.File` | 条件付き |
| `files.close` | `files.File` | `void` | 条件付き |
| `files.read_line` | `files.File` | `str?` | 条件付き |
| `files.lines` | `str` | `stream[str]` | 条件付き |
| `files.size` | `str` | `int` | 条件付き |
| `files.copy` | `str, str` | `void` | 条件付き |
| `files.rename` | `str, str` | `void` | 条件付き |
| `files.remove` | `str` | `void` | 条件付き |
| `files.read` | `files.File, int` | `bytes` | 条件付き |
| `files.write` | `files.File, bytes` | `void` | 条件付き |
| `files.exists` | `str` | `bool` | 条件付き |
| `files.is_dir` | `str` | `bool` | 条件付き |
| `files.list_dir` | `str` | `str[]` | 条件付き |
| `files.create_dir` | `str` | `void` | 条件付き |

### `net`

通常のソケットは生成したスレッド内だけで利用できる。共有TCPは読み取り1件と書き込み1件を同時に利用できる。同方向の競合は `ResourceLimitError`。接続先、ポート、通信相手との競合は利用者が管理する。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `net.tcp_connect` | `str, int` | `net.TcpStream` | 条件付き |
| `net.tcp_share` | `net.TcpStream` | `net.SharedTcpStream` | 条件付き |
| `net.tcp_read` | `net.TcpStream, int` | `bytes` | 条件付き |
| `net.tcp_read` | `net.SharedTcpStream, int` | `bytes` | 条件付き |
| `net.tcp_write` | `net.TcpStream, bytes` | `void` | 条件付き |
| `net.tcp_write` | `net.SharedTcpStream, bytes` | `void` | 条件付き |
| `net.tcp_close` | `net.TcpStream` | `void` | 条件付き |
| `net.tcp_close` | `net.SharedTcpStream` | `void` | 条件付き |
| `net.tcp_close` | `net.TcpListener` | `void` | 条件付き |
| `net.tcp_listen` | `str, int` | `net.TcpListener` | 条件付き |
| `net.tcp_accept` | `net.TcpListener` | `net.TcpStream` | 条件付き |
| `net.tcp_accept` | `net.TcpListener, float` | `net.TcpStream` | 条件付き |
| `net.tcp_local_port` | `net.TcpListener` | `int` | 条件付き |
| `net.udp_bind` | `str, int` | `net.UdpSocket` | 条件付き |
| `net.udp_local_port` | `net.UdpSocket` | `int` | 条件付き |
| `net.udp_send` | `net.UdpSocket, str, int, bytes` | `void` | 条件付き |
| `net.udp_recv` | `net.UdpSocket` | `net.Datagram` | 条件付き |
| `net.udp_close` | `net.UdpSocket` | `void` | 条件付き |

### `base64`

独立したバイト列と文字列を扱う。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `base64.encode` | `bytes` | `str` | 利用可 |
| `base64.decode` | `str` | `bytes` | 利用可 |

### `url`

独立したURL値と文字列を扱う。

| API | 引数型 | 戻り値型 | 判定 |
| --- | --- | --- | --- |
| `url.parse` | `str` | `url.Url` | 利用可 |
| `url.escape` | `str` | `str` | 利用可 |
| `url.unescape` | `str` | `str` | 利用可 |

<!-- abi-functions-end -->

## 組み込み関数

配列、辞書、集合、文字列は自スレッドのヒープ内で操作する。`print` は1回の出力をひとまとまりにするが、スレッド間の出力順は保証しない。標準入力は main とワーカーで利用できる。同時読み取りは1本だけに制限し、競合した呼び出しは `ResourceLimitError` で拒否する。`is_closed` の条件は「契約と標準メソッド」を参照。ジェネリック型族・可変長引数はまとめて示す。

<!-- builtins-begin -->

| API | 書式 | 判定 |
| --- | --- | --- |
| `print` | `(scalar/Optional/null ... 0+) -> void` | 利用可 |
| `input` | `() -> str` | 条件付き |
| `input` | `(prompt: str) -> str` | 条件付き |
| `read_line` | `() -> str?` | 条件付き |
| `int` | `(value: int) -> int` | 利用可 |
| `int` | `(value: byte) -> int` | 利用可 |
| `int` | `(value: float) -> int` | 利用可 |
| `int` | `(value: str) -> int` | 利用可 |
| `float` | `(value: float) -> float` | 利用可 |
| `float` | `(value: int) -> float` | 利用可 |
| `float` | `(value: byte) -> float` | 利用可 |
| `float` | `(value: str) -> float` | 利用可 |
| `bool` | `(value: bool) -> bool` | 利用可 |
| `bool` | `(value: int) -> bool` | 利用可 |
| `bool` | `(value: byte) -> bool` | 利用可 |
| `bool` | `(value: float) -> bool` | 利用可 |
| `bool` | `(value: str) -> bool` | 利用可 |
| `bool` | `(value: T array) -> bool` | 利用可 |
| `str` | `(value: str) -> str` | 利用可 |
| `str` | `(value: int) -> str` | 利用可 |
| `str` | `(value: byte) -> str` | 利用可 |
| `str` | `(value: float) -> str` | 利用可 |
| `str` | `(value: bool) -> str` | 利用可 |
| `str` | `(value: null) -> str` | 利用可 |
| `str` | `(value: Optional<printable>) -> str` | 利用可 |
| `byte` | `(value: int) -> byte` | 利用可 |
| `len` | `(value: bytes) -> int` | 利用可 |
| `len` | `(value: T array) -> int` | 利用可 |
| `len` | `(value: dict[K,V]) -> int` | 利用可 |
| `len` | `(value: set[T]) -> int` | 利用可 |
| `len` | `(value: T array, dimension: int) -> int` | 利用可 |
| `is_closed` | `(value: files.File) -> bool` | 条件付き |
| `is_closed` | `(value: net.TcpStream) -> bool` | 条件付き |
| `is_closed` | `(value: net.SharedTcpStream) -> bool` | 条件付き |
| `is_closed` | `(value: net.TcpListener) -> bool` | 条件付き |
| `is_closed` | `(value: net.UdpSocket) -> bool` | 条件付き |
| `is_closed` | `(value: stream[T]) -> bool` | 条件付き |
| `is_closed` | `[T:Closeable](value: T) -> bool` | 条件付き |
| `format` | `(pattern: str constant, value...) -> str` | 利用可 |
| `array` | `(initial: T, first: int, dimensions...) -> T array` | 利用可 |
| `copy` | `(value: T array) -> T array` | 利用可 |
| `copy` | `(value: dict[K,V]) -> dict[K,V]` | 利用可 |
| `copy` | `(value: set[T]) -> set[T]` | 利用可 |
| `copy` | `(value: bytes) -> bytes` | 利用可 |
| `append` | `(target: T[], value: T) -> void` | 利用可 |
| `append` | `(target: bytes, value: int/byte) -> void` | 利用可 |
| `remove_at` | `(target: T[], index: int) -> void` | 利用可 |
| `sort` | `(target: byte[]) -> void` | 利用可 |
| `sort` | `(target: int[]) -> void` | 利用可 |
| `sort` | `(target: float[]) -> void` | 利用可 |
| `sort` | `(target: str[]) -> void` | 利用可 |
| `reverse` | `(target: T[]) -> void` | 利用可 |
| `encode` | `(text: str) -> bytes` | 利用可 |
| `decode` | `(data: bytes) -> str` | 利用可 |
| `slice` | `(data: bytes, start: int, count: int) -> bytes` | 利用可 |
| `get` | `(target: dict[K,V], key: K) -> V?` | 利用可 |
| `get` | `(target: dict[K,V?], key: K) -> V?` | 利用可 |
| `remove` | `(target: dict[K,V], key: K) -> void` | 利用可 |
| `keys` | `(target: dict[K,V]) -> K[]` | 利用可 |
| `values` | `(target: dict[K,V]) -> V[]` | 利用可 |
| `add` | `(target: set[T], value: T) -> void` | 利用可 |
| `union` | `(left: set[T], right: set[T]) -> set[T]` | 利用可 |
| `intersection` | `(left: set[T], right: set[T]) -> set[T]` | 利用可 |
| `contains` | `(target: int[], value: int/byte) -> bool` | 利用可 |
| `contains` | `(target: byte[], value: int/byte) -> bool` | 利用可 |
| `contains` | `(target: int[], value: float) -> bool` | 利用可 |
| `contains` | `(target: byte[], value: float) -> bool` | 利用可 |
| `contains` | `(target: float[], value: float/promotable) -> bool` | 利用可 |
| `contains` | `(target: bool[], value: bool) -> bool` | 利用可 |
| `contains` | `(target: enum E[], value: E) -> bool` | 利用可 |
| `contains` | `(target: str[], value: str) -> bool` | 利用可 |
| `contains` | `(target: float?[], value: float?) -> bool` | 利用可 |
| `contains` | `(target: T? comparable[], value: T?) -> bool` | 利用可 |
| `contains` | `(target: dict[K,V], key: K) -> bool` | 利用可 |
| `contains` | `(target: set[T], value: T) -> bool` | 利用可 |

<!-- builtins-end -->

## コンパイラが展開するモジュール関数

JSONの型制約は通常どおり適用される。testの失敗は自スレッド内の例外である。`test.assert_throws` は具体的なcallbackの安全性を確認できる場合だけ利用できる。Eは標準例外型を示す。

<!-- compiler-functions-begin -->

| API | 書式 | 判定 |
| --- | --- | --- |
| `json.decode` | `[T](text: str) -> T` | 利用可 |
| `json.encode` | `(value: T) -> str` | 利用可 |
| `test.assert` | `(condition: bool) -> void` | 利用可 |
| `test.assert` | `(condition: bool, fail_msg: str?) -> void` | 利用可 |
| `test.assert_equal` | `(actual: comparable, expected: compatible) -> void` | 利用可 |
| `test.assert_equal` | `(comparable, compatible, fail_msg: str?) -> void` | 利用可 |
| `test.assert_throws` | `[E](action: func()) -> void` | 条件付き |
| `test.assert_throws` | `[E](action: func(), fail_msg: str?) -> void` | 条件付き |
| `thread.spawn` | `(func) -> Thread[T]` | mainのみ |
| `thread.spawn` | `(func, value) -> Thread[T]` | mainのみ |
| `thread.channel` | `[T](capacity: int) -> Channel[T]` | 条件付き |
| `thread.count` | `() -> int` | 利用可 |

<!-- compiler-functions-end -->

`thread.spawn` は具体化した名前付きトップレベル関数を開始する。戻り値がない場合は `Thread[void]` を返す。`thread.channel` は転送可能な型と正の容量を必要とする。

## 契約と標準メソッド

組み込み `Closeable` と `ContextManager[T]` のメソッドは、具体化した実装と、その呼出先の安全性を検査する。`with` で暗黙に呼ばれる `enter` と `exit` も同じ条件に従う。標準のFile・ソケットでは自身を返す `enter` と既存のclose操作を行う `exit` を使用する。

<!-- methods-begin -->

| API | 書式 | 判定 |
| --- | --- | --- |
| `files.File.close` | `() -> void` | 条件付き |
| `files.File.is_closed` | `() -> bool` | 条件付き |
| `files.File.enter` | `() -> files.File` | 条件付き |
| `files.File.exit` | `() -> void` | 条件付き |
| `net.TcpStream.close` | `() -> void` | 条件付き |
| `net.TcpStream.is_closed` | `() -> bool` | 条件付き |
| `net.TcpStream.enter` | `() -> net.TcpStream` | 条件付き |
| `net.TcpStream.exit` | `() -> void` | 条件付き |
| `net.SharedTcpStream.close` | `() -> void` | 条件付き |
| `net.SharedTcpStream.is_closed` | `() -> bool` | 条件付き |
| `net.SharedTcpStream.enter` | `() -> net.SharedTcpStream` | 条件付き |
| `net.SharedTcpStream.exit` | `() -> void` | 条件付き |
| `net.TcpListener.close` | `() -> void` | 条件付き |
| `net.TcpListener.is_closed` | `() -> bool` | 条件付き |
| `net.TcpListener.enter` | `() -> net.TcpListener` | 条件付き |
| `net.TcpListener.exit` | `() -> void` | 条件付き |
| `net.UdpSocket.close` | `() -> void` | 条件付き |
| `net.UdpSocket.is_closed` | `() -> bool` | 条件付き |
| `net.UdpSocket.enter` | `() -> net.UdpSocket` | 条件付き |
| `net.UdpSocket.exit` | `() -> void` | 条件付き |
| `ContextManager[T].enter` | `() -> T` | 条件付き |
| `ContextManager[T].exit` | `() -> void` | 条件付き |
| `Closeable.close` | `() -> void` | 条件付き |
| `Closeable.is_closed` | `() -> bool` | 条件付き |

<!-- methods-end -->

## スレッドとチャネルのメソッド

端点の状態・型・権限、待機の規則は[thread](XBN-LIBRARY-REFERENCE.md#thread)に従う。`Thread[T]` 自体はワーカーへ転送できない。`join` と `state` はハンドルを所有するスレッドで利用する。

<!-- thread-methods-begin -->

| API | 書式 | 判定 |
| --- | --- | --- |
| `thread.Channel[T].take_sender` | `() -> Sender[T]` | 条件付き |
| `thread.Channel[T].take_receiver` | `() -> Receiver[T]` | 条件付き |
| `thread.Sender[T].send` | `(T) -> void` | 条件付き |
| `thread.Sender[T].send` | `(T, float) -> void` | 条件付き |
| `thread.Receiver[T].receive` | `() -> T` | 条件付き |
| `thread.Receiver[T].receive` | `(float) -> T` | 条件付き |
| `thread.Sender[T].close` | `() -> void` | 条件付き |
| `thread.Receiver[T].close` | `() -> void` | 条件付き |
| `thread.Thread[T].join` | `() -> T` | 条件付き |
| `thread.Thread[T].join` | `(float) -> T` | 条件付き |
| `thread.Thread[void].join` | `() -> void` | 条件付き |
| `thread.Thread[void].join` | `(float) -> void` | 条件付き |
| `thread.Thread[T].state` | `() -> State` | 条件付き |

<!-- thread-methods-end -->

## 公開定数と列挙型の値

書き換えられない値であり、ワーカーから読み取れる。

<!-- constants-begin -->

| 名前 | 型 | 判定 |
| --- | --- | --- |
| `math.PI` | `float` | 利用可 |
| `math.E` | `float` | 利用可 |
| `datetime.Zone.Local` | `datetime.Zone` | 利用可 |
| `datetime.Zone.Utc` | `datetime.Zone` | 利用可 |
| `thread.MAX_THREADS` | `int` | 利用可 |
| `thread.State.Running` | `thread.State` | 利用可 |
| `thread.State.Completed` | `thread.State` | 利用可 |
| `thread.State.Failed` | `thread.State` | 利用可 |

<!-- constants-end -->

## 公開型と転送条件

標準の値型は内容を独立した値として複製する。ローカル利用の可否と、別スレッドへの転送の可否は異なる。

<!-- types-begin -->

| 型 | 判定 | 転送条件 |
| --- | --- | --- |
| `files.File` | 条件付き | 転送禁止 |
| `net.TcpStream` | 条件付き | 転送禁止 |
| `net.SharedTcpStream` | 条件付き | 開始引数に限り接続を共有 |
| `net.TcpListener` | 条件付き | 転送禁止 |
| `net.UdpSocket` | 条件付き | 転送禁止 |
| `system.ProcessResult` | 利用可 | record再帰コピー |
| `net.Datagram` | 利用可 | record再帰コピー |
| `json.Json` | 利用可 | 所有treeを深くclone |
| `datetime.Date` | 利用可 | record再帰コピー |
| `datetime.Time` | 利用可 | record再帰コピー |
| `datetime.DateTime` | 利用可 | UTC時刻の値をコピー |
| `datetime.Zone` | 利用可 | enum wordコピー |
| `datetime.Duration` | 利用可 | TimeDelta値コピー |
| `http.Options` | 利用可 | record再帰コピー |
| `http.Response` | 利用可 | record再帰コピー |
| `regex.Regex` | 利用可 | patternから独立して再コンパイル |
| `url.Url` | 利用可 | record再帰コピー |
| `thread.State` | 利用可 | enumの値をコピー |
| `thread.Thread[T]` | 条件付き | 転送禁止 |
| `thread.Channel[T]` | 条件付き | 転送禁止 |
| `thread.Sender[T]` | 条件付き | 開始時の引数に限り端点を共有 |
| `thread.Receiver[T]` | 条件付き | 開始時の引数に限り端点を共有 |

<!-- types-end -->

## 標準型のフィールド

フィールドは呼出元のヒープに属する。既存の読み取り専用フィールドの制約は同じである。

<!-- fields-begin -->

| フィールド | 型 | 判定 |
| --- | --- | --- |
| `system.ProcessResult.exit_code` | `int?` | 利用可 |
| `system.ProcessResult.stdout` | `bytes` | 利用可 |
| `system.ProcessResult.stderr` | `bytes` | 利用可 |
| `net.Datagram.data` | `bytes` | 利用可 |
| `net.Datagram.sender_host` | `str` | 利用可 |
| `net.Datagram.sender_port` | `int` | 利用可 |
| `datetime.Date.year` | `int` | 利用可 |
| `datetime.Date.month` | `int` | 利用可 |
| `datetime.Date.day` | `int` | 利用可 |
| `datetime.Time.hour` | `int` | 利用可 |
| `datetime.Time.minute` | `int` | 利用可 |
| `datetime.Time.second` | `int` | 利用可 |
| `http.Options.timeout` | `float` | 利用可 |
| `http.Options.headers` | `dict[str,str]` | 利用可 |
| `url.Url.scheme` | `str` | 利用可 |
| `url.Url.host` | `str` | 利用可 |
| `url.Url.port` | `int?` | 利用可 |
| `url.Url.path` | `str` | 利用可 |
| `url.Url.query` | `str?` | 利用可 |
| `url.Url.fragment` | `str?` | 利用可 |
| `http.Response.status` | `int` | 利用可 |
| `http.Response.headers` | `dict[str,str[]]` | 利用可 |
| `http.Response.body_bytes` | `bytes` | 利用可 |

<!-- fields-end -->

## 標準例外コンストラクター

例外は自スレッドのヒープに生成する。例外値の転送では、型、メッセージ、発生位置、呼び出し履歴をコピーする。コピー先の別名関係も維持する。未捕捉のワーカー例外は `join` の専用経路で再現する。

<!-- exceptions-begin -->

| API | 書式 | 判定 |
| --- | --- | --- |
| `Error` | `(message: str) -> Error` | 利用可 |
| `FileError` | `(message: str) -> FileError` | 利用可 |
| `NetworkError` | `(message: str) -> NetworkError` | 利用可 |
| `ProcessError` | `(message: str) -> ProcessError` | 利用可 |
| `ValueError` | `(message: str) -> ValueError` | 利用可 |
| `IndexError` | `(message: str) -> IndexError` | 利用可 |
| `KeyError` | `(message: str) -> KeyError` | 利用可 |
| `ZeroDivisionError` | `(message: str) -> ZeroDivisionError` | 利用可 |
| `OverflowError` | `(message: str) -> OverflowError` | 利用可 |
| `EOFError` | `(message: str) -> EOFError` | 利用可 |
| `AssertionError` | `(message: str) -> AssertionError` | 利用可 |
| `TimeoutError` | `(message: str) -> TimeoutError` | 利用可 |
| `ResourceLimitError` | `(message: str) -> ResourceLimitError` | 利用可 |

<!-- exceptions-end -->

## 暗黙操作

JSONインデックスの読み取り、DateTimeとDurationの加減算・差分はローカル値の操作なので利用できる。streamの開始・反復・終了は条件付きで利用できる。streamの生成・再開・終了処理に含まれる呼出先は静的に検査する。

## 制約

- 変更可能なモジュール変数をワーカーから参照・変更しない。
- `thread.spawn()` は実行プログラムでのみ利用できる。XBN 製外部ライブラリ（`--emit=lib`）からスレッドを開始できない。
- 未確認の標準API、呼出先が不明な関数値、許可がない外部APIを利用しない。Rust製外部APIの `thread_safe` は作者の保証を必要とする。
- ファイル、通常のソケット、stream、Rust管理参照、Threadハンドル、Channel生成値を別スレッドへ転送しない。チャネル端点と共有TCPを共有できるのは開始時の引数に限る。
- 同じファイルへの変更、外部のネットワーク資源、一般のデッドロックは自動調整しない。
