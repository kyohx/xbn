#!/usr/bin/env python3
"""Compare prebuilt native executables. Requires POSIX wait4, Python 3.9+."""
import argparse
import hashlib
import json
import os
import platform
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

CASES = {"scalar": (32, 1_000_000), "array": (32, 120_000),
         "dict": (32, 30_000), "stream": (32, 60_000), "orders": (1, 30_000), "cycles": (1, 20_000)}


def probe(command, instrument=False):
    """wait4 gives peak RSS for this child alone, not the previous maximum."""
    env = os.environ.copy()
    env.pop("XBN_GC_METRICS", None)
    if instrument:
        env["XBN_GC_METRICS"] = "1"
    def timed_out(*_):
        raise TimeoutError(f"timeout (120 s): {command}")
    previous = signal.signal(signal.SIGALRM, timed_out)
    try:
        with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
            t = time.monotonic_ns()
            with subprocess.Popen(command, stdout=out, stderr=err, env=env) as child:
                try:
                    signal.alarm(120)
                    _, status, usage = os.wait4(child.pid, 0)
                    child.returncode = os.waitstatus_to_exitcode(status)
                except BaseException:
                    child.kill()
                    child.wait()
                    raise
                finally:
                    signal.alarm(0)
            wall = time.monotonic_ns() - t
            out.seek(0)
            err.seek(0)
            stdout, stderr = out.read().decode().strip(), err.read().decode().strip()
    finally:
        signal.signal(signal.SIGALRM, previous)
    if child.returncode:
        raise RuntimeError(f"{command}: exit {child.returncode}: {stderr} {stdout}")
    counters = {}
    if instrument:
        lines = [line.split() for line in stderr.splitlines()]
        if len(lines) != 1 or lines[0][:1] != ["XBN_GC_METRICS"]:
            raise RuntimeError(f"expected one metrics line: {stderr!r}")
        counters = {k: int(v) for k, v in (item.split("=") for item in lines[0][1:])}
        required = {"registered", "duplicate", "stale", "popped", "nodes", "slots", "slices",
                    "work", "max_work", "max_pause_ns", "finalized"}
        if not required.issubset(counters):
            raise ValueError(f"missing GC metrics: {required - counters.keys()}")
        for name, numerator, denominator in (
            ("duplicate_pct", counters["duplicate"], counters["registered"] + counters["duplicate"]),
            ("stale_pct", counters["stale"], counters["popped"]),
        ):
            if denominator:
                counters[name] = 100 * numerator / denominator
    elif stderr:
        raise RuntimeError(f"{command}: unexpected stderr: {stderr}")
    # Darwin reports bytes, Linux KiB.
    rss = usage.ru_maxrss if sys.platform == "darwin" else usage.ru_maxrss * 1024
    return stdout, {"wall_ns": wall, "rss_bytes": rss,
                    "cpu_ns": round((usage.ru_utime + usage.ru_stime) * 1e9)}, counters


def run_common(path, mode, n, instrument=False):
    out, row, counters = probe([path, mode, str(n)], instrument)
    value, row["kernel_ns"] = map(int, out.split())
    expected = {"orders": 60 * n, "cycles": n}.get(mode, n * (n + 1) // 2)
    if value != expected:
        raise ValueError(f"{path} {mode} {n}: expected {expected}, got {value}")
    if instrument and mode == "cycles" and n > 1 and not counters["finalized"]:
        raise ValueError("repeated cycles: no tracked object was reclaimed")
    return row | counters


def run_manual(path, n, instrument=False):
    out, row, counters = probe([path, str(n)], instrument)
    size, calls, zero, recovered, longest, elapsed, pending, last = out.split()
    if int(size) != n or (pending, last) != ("false", "0"):
        raise ValueError(f"unfinished manual workload: {out}")
    if instrument and not counters["finalized"]:
        raise ValueError("manual workload: no tracked object was reclaimed")
    return row | {"calls": int(calls), "zero_calls": int(zero),
                  "manual_finalized": int(recovered), "max_call_ns": int(longest),
                  "drain_ns": int(elapsed)} | counters


def summary(rows):
    result = {}
    for key in sorted(set().union(*rows)):
        values = [row[key] for row in rows if key in row]
        result[key] = [min(values), statistics.median(values), max(values)]
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ["base", "head", "manual", "metrics", "manual-metrics"]:
        parser.add_argument("--" + key, type=Path, required=True, help="native executable")
    parser.add_argument("--repeats", type=int, default=11)
    parser.add_argument("--warmups", type=int, default=2)
    args = parser.parse_args()
    if args.repeats < 1 or args.warmups < 0:
        parser.error("need at least one repetition and nonnegative warmups")
    def emit(data):
        print(json.dumps(data, sort_keys=True), flush=True)
    emit({"executables_sha256": {key: hashlib.sha256(getattr(args, key).read_bytes()).hexdigest()
                                  for key in ("base", "head", "manual", "metrics", "manual_metrics")},
          "platform": platform.system(), "release": platform.release(), "cpu": platform.machine(),
          "warmups": args.warmups, "repeats": args.repeats, "summary_order": ["min", "median", "max"]})
    for mode, sizes in CASES.items():
        for n in sizes:
            paths = [("base", args.base.resolve()), ("head", args.head.resolve())]
            samples = {"base": [], "head": []}
            for i in range(-args.warmups, args.repeats):
                for label, path in (paths if i % 2 == 0 else reversed(paths)):
                    row = run_common(path, mode, n)
                    if i >= 0:
                        samples[label].append(row)
            case = {"case": mode, "size": n}
            emit(case | {"samples": samples, "summary": {k: summary(v) for k, v in samples.items()}})
            measured = [run_common(args.metrics.resolve(), mode, n, True) for _ in range(args.repeats)]
            emit(case | {"instrumented": summary(measured)})
    for n in (1, 4096):
        for key, path, instr in [("manual", args.manual, False),
                                 ("manual_instrumented", args.manual_metrics, True)]:
            for _ in range(args.warmups):
                run_manual(path.resolve(), n, instr)
            rows = [run_manual(path.resolve(), n, instr) for _ in range(args.repeats)]
            emit({"size": n, key: summary(rows), "samples": rows})


if __name__ == "__main__":
    main()
