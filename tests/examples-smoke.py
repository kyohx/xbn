#!/usr/bin/env python3
"""Check every example and run representative offline example scenarios."""

import argparse
import json
import os
from pathlib import Path
import re
import runpy
import tempfile

ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = ROOT / "examples"
run = runpy.run_path(str(ROOT / "tests/stdlib-smoke.py"))["run"]


def check_examples(xbn: Path, work: Path, *, build_once=False):
    def program(name):
        source = EXAMPLES / f"{name}.xbn"
        if not build_once:
            return [xbn, "run", source, "--"]
        # Windows MSVC's development compiler supports executable builds.
        binary = work / (name + (".exe" if os.name == "nt" else ""))
        run([xbn, "build", source, "-o", binary])
        return [binary]

    def expect(command, *args, output, status=0, stdin=b""):
        return run([*command, *args], stdout=output.encode("utf-8"), status=status, stdin=stdin)

    for source in sorted(EXAMPLES.glob("*.xbn")):
        run([xbn, "check", source])

    # New examples are deterministic, including the blocked worker at zero timeout.
    for name, output in (
        ("json-orders", '[{"category":"books","total":300},{"category":"food","total":250}]\n'),
        ("event-duration", "2026-12-20T00:00:00+00:00\n2026-12-20T00:02:30+00:00\n経過時間: 150.0 秒\n"),
        ("thread-channel", "10\n20\ndone\n"),
        ("thread-state", "64 1\ntrue\nまだ待機中です\n42\n0 true\n"),
    ):
        expect(program(name), output=output)

    # Game events can arrive in any order across workers; each worker's
    # events must stay ordered, with final scores matching its discoveries.
    treasure = program("thread-treasure")
    for args, searches in (((), 10), (("1",), 1)):
        result = run([*treasure, *args], stdout=None).decode("utf-8").splitlines()
        assert result[0] == f"宝探しレース！ 二人で{searches}回ずつ探索します。"
        assert len(result) == 2 * searches + 4, result
        names = ("アオ", "ミドリ")
        progress = {name: (0, 0, 0) for name in names}
        for line in result[1:-3]:
            match = re.fullmatch(r"(アオ|ミドリ): ([0-9]+)回目、金貨 ([0-9]+)枚、宝石 ([0-9]+)個", line)
            assert match, line
            name, step, coins, jewels = match.groups()
            step, coins, jewels = int(step), int(coins), int(jewels)
            old_step, old_coins, old_jewels = progress[name]
            assert step == old_step + 1
            assert (coins - old_coins, jewels - old_jewels) in ((0, 0), (1, 0), (0, 1))
            progress[name] = (step, coins, jewels)
        scores = []
        for name, line in zip(names, result[-3:-1]):
            step, coins, jewels = progress[name]
            assert step == searches
            score = coins + 5 * jewels
            scores.append(score)
            assert line == f"{name}: 金貨 {coins}枚、宝石 {jewels}個、{score}点"
        if scores[0] == scores[1]:
            assert result[-1] == "引き分け！"
        else:
            winner = names[0] if scores[0] > scores[1] else names[1]
            assert result[-1] == f"{winner}の勝ち！"

    treasure_usage = "使い方: xbn run examples/thread-treasure.xbn -- <探索回数 1〜100>\n"
    expect(treasure, "0", output=treasure_usage, status=1)
    expect(treasure, "101", output=treasure_usage, status=1)

    data = work / "data"
    data.mkdir()
    (data / "sales.txt").write_bytes(b"100\n250\n")
    (data / "other.bin").write_bytes(b"abc")
    (data / "folder.txt").mkdir()
    index = program("file-index")
    expect(index, data, "txt", output="sales.txt 8\n")
    expect(index, data, output="other.bin 3\nsales.txt 8\n")
    expect(index, work / "missing", output="ファイルの情報を取得できませんでした。\n", status=1)

    sales = program("sales-file")
    expect(sales, EXAMPLES / "data/sales.txt", output="350\n")
    expect(sales, output="使い方: xbn run examples/sales-file.xbn -- 売上ファイル\n", status=1)
    expect(sales, work / "missing", output="売上ファイルを読み取れませんでした。\n", status=1)
    invalid = work / "invalid.txt"
    invalid.write_bytes(b"100\nnot-a-number\n")
    expect(sales, invalid, output="売上ファイルには1行ずつ整数を入力してください。\n", status=1)
    invalid.write_bytes(b"9223372036854775807\n1\n")
    expect(sales, invalid, output="売上の合計が整数の範囲を超えました。\n", status=1)

    # The debug option tests decoding/formatting without a real HTTP request.
    weather = program("weather")
    forecast = EXAMPLES / "data/forecast.json"
    expect(weather, "--debug", forecast, output=(
        "サンプル気象台  2026-12-20T09:00:00+09:00 発表\n\n"
        "天気\n  サンプル地域\n    2026-12-20  晴れ\n\n"
        "降水確率（日本時間・6時間ごと）\n  サンプル地域\n    2026-12-20T12:00  10%\n"
    ))
    bad_forecast = work / "bad.json"
    bad_forecast.write_bytes(b"[]")
    expect(weather, "--debug", bad_forecast,
           output="予報データの形式、または予報エリアコードを確認してください。\n", status=1)
    payload = json.loads(forecast.read_text(encoding="utf-8"))
    payload[0]["timeSeries"] = []
    bad_forecast.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
    expect(weather, "--debug", bad_forecast,
           output="予報データの形式、または予報エリアコードを確認してください。\n", status=1)
    payload = json.loads(forecast.read_text(encoding="utf-8"))
    payload[0]["timeSeries"][0]["areas"][0]["weathers"] = []
    bad_forecast.write_text(json.dumps(payload, ensure_ascii=False), encoding="utf-8")
    expect(weather, "--debug", bad_forecast, output=(
        "サンプル気象台  2026-12-20T09:00:00+09:00 発表\n\n天気\n"
        "予報データの形式、または予報エリアコードを確認してください。\n"
    ), status=1)

    # Preserve the existing bytes-based sieve and timing boundary.
    sieve = program("sieve")
    flags = work / "flags.bin"
    flags.write_bytes(bytes(101))
    assert re.fullmatch(rb"25 [0-9]+\n", run([*sieve, flags], stdout=None))
    expect(sieve, output="使い方: xbn run examples/sieve.xbn -- ゼロ埋めファイル\n", status=1)
    flags.write_bytes(b"")
    expect(sieve, flags, output="ふるい用のファイルは1バイト以上必要です。\n", status=1)

    ccr = program("ccr")
    expect(ccr, "1", "2", output="使い方: ccr <ラウンド数(1-100まで)>\n", status=1)
    # A /quit command exits before any random draws.
    result = run([*ccr, "1"], stdout=None, stdin=b"/quit\n")
    assert "ラウンド 1\n".encode() in result and result.endswith("Enterで振る（/quitで終了）> ".encode())

    # The file example writes only into its isolated working directory.
    log = program("logged-file")
    here = Path.cwd()
    try:
        os.chdir(work)
        expect(log, output="closed: log.txt\ntrue\n")
        assert (work / "log.txt").read_bytes() == b"hello"
    finally:
        os.chdir(here)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("xbn", type=Path)
    parser.add_argument("--build-once", action="store_true")
    args = parser.parse_args()
    xbn = args.xbn.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="xbn-example-") as temporary:
        check_examples(xbn, Path(temporary).resolve(), build_once=args.build_once)
    print("Example smoke tests passed")


if __name__ == "__main__":
    main()
