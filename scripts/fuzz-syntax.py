#!/usr/bin/env python3
"""Bounded syntax property exploration, artifact saving, shrinking and replay."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import random
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
FRAGMENTS = ["(", ")", "[", "]", "{", "}", 'f"', '"', '"""', "/*", "*/", "'", "\r\n", "\n", "日本語", "**", "??", "\\u{", "\0", "not ", "func", "endif", ":04d"]


def build_probe():
    result = subprocess.run(["cargo", "test", "--locked", "-p", "xb-syntax", "--lib", "--no-run", "--message-format=json"], cwd=ROOT, text=True, stdout=subprocess.PIPE, check=True)
    for line in result.stdout.splitlines():
        item = json.loads(line)
        if item.get("reason") == "compiler-artifact" and item.get("target", {}).get("name") == "xb_syntax" and item.get("profile", {}).get("test") and item.get("executable"):
            return [item["executable"], "--exact", "properties::replay", "--ignored", "--nocapture", "--test-threads=1"]
    raise RuntimeError("syntax test executable was not produced")


def invoke(command, source, directory, timeout, memory_mib):
    path = Path(directory) / "input.xbn"
    path.write_bytes(source.encode("utf-8"))
    env = {**os.environ, "XBN_FUZZ_INPUT": str(path)}
    kwargs = {}
    if sys.platform.startswith("linux"):
        import resource
        def limits():
            resource.setrlimit(resource.RLIMIT_AS, (memory_mib * 1024 * 1024,) * 2)
            resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
            resource.setrlimit(resource.RLIMIT_CPU, (math.ceil(timeout) + 1,) * 2)
        kwargs["preexec_fn"] = limits
    try:
        result = subprocess.run(command, cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout, **kwargs)
    except subprocess.TimeoutExpired as error:
        return "timeout", error.stdout or b""
    if result.returncode:
        return "crash" if result.returncode < 0 else "property", result.stdout
    return None, result.stdout


def mutate(rng, seed, max_bytes):
    text = seed
    for _ in range(rng.randint(1, 6)):
        position = rng.randrange(len(text) + 1)
        operation = rng.randrange(4)
        if operation == 0:
            text = text[:position] + text[position + rng.randint(1, 16):]
        elif operation == 1:
            text = text[:position] + rng.choice(FRAGMENTS) + text[position:]
        elif operation == 2:
            chunk = text[position:position + rng.randint(1, 32)]
            text = text[:position] + chunk * rng.randint(2, 8) + text[position:]
        else:
            depth = rng.choice([1, 2, 8, 64, 127, 128, 129, 300])
            opening, closing = rng.choice([("(", ")"), ("[", "]"), ('f"{', '}"'), ("set[", "]")])
            text = text[:position] + opening * depth + "1" + closing * depth + text[position:]
    return text.encode("utf-8")[:max_bytes].decode("utf-8", errors="ignore")


def shrink(source, fails, seconds):
    deadline = time.monotonic() + seconds
    width = max(1, len(source) // 2)
    while width and time.monotonic() < deadline:
        position = 0
        while position < len(source) and time.monotonic() < deadline:
            candidate = source[:position] + source[position + width:]
            if fails(candidate):
                source = candidate
            else:
                position += width
        width //= 2
    return source


def save_failure(source, kind, output, destination, metadata, predicate, shrink_seconds):
    destination = Path(destination)
    destination.mkdir(parents=True, exist_ok=True)
    stem = destination / hashlib.sha256(source.encode()).hexdigest()[:16]
    stem.with_suffix(".xbn").write_bytes(source.encode())
    stem.with_suffix(".log").write_bytes(output)
    stem.with_suffix(".json").write_text(json.dumps({**metadata, "failure": kind}, ensure_ascii=False, indent=2) + "\n")
    # Save the original first, including when shrinking is interrupted.
    minimized = shrink(source, predicate, shrink_seconds)
    minimum = stem.with_suffix(".min.xbn")
    minimum.write_bytes(minimized.encode())
    return minimum


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=float, default=60)
    parser.add_argument("--seed", type=int, default=63)
    parser.add_argument("--max-bytes", type=int, default=4096)
    parser.add_argument("--timeout", type=float, default=2)
    parser.add_argument("--memory-mib", type=int, default=512)
    parser.add_argument("--shrink-seconds", type=float, default=20)
    parser.add_argument("--artifacts", type=Path, default=ROOT / "target/syntax-failures")
    parser.add_argument("--replay", type=Path)
    args = parser.parse_args()
    if args.seconds <= 0 or args.timeout <= 0 or args.max_bytes <= 0 or args.memory_mib <= 0 or args.shrink_seconds < 0:
        parser.error("budgets must be positive (shrink-seconds may be zero)")
    command = build_probe()
    memory = f"{args.memory_mib} MiB address space" if sys.platform.startswith("linux") else "external memory limit required; --memory-mib is Linux-only"
    print(f"{platform.platform()}; seed={args.seed}; max_bytes={args.max_bytes}; timeout={args.timeout}s; memory={memory}", flush=True)
    with tempfile.TemporaryDirectory(prefix="xbn-syntax-fuzz-") as directory:
        if args.replay:
            kind, output = invoke(command, args.replay.read_bytes().decode("utf-8"), directory, args.timeout, args.memory_mib)
            sys.stdout.buffer.write(output)
            return int(kind is not None)
        corpus = ["", "let x = 1\r\n", "let x = ", "'日本語\r\n"]
        corpus.extend(path.read_bytes().decode("utf-8") for path in sorted((ROOT / "tests/fixtures/fuzz").glob("*.xbn")))
        corpus.extend(path.read_bytes().decode("utf-8") for path in sorted((ROOT / "examples").glob("*.xbn")) if path.stat().st_size <= args.max_bytes)
        corpus = [source.encode("utf-8")[:args.max_bytes].decode("utf-8", errors="ignore") for source in corpus]
        rng = random.Random(args.seed)
        started = time.monotonic()
        cases = 0
        while time.monotonic() - started < args.seconds:
            source = corpus[cases] if cases < len(corpus) else mutate(rng, rng.choice(corpus), args.max_bytes)
            cases += 1
            kind, output = invoke(command, source, directory, args.timeout, args.memory_mib)
            if kind:
                metadata = {"seed": args.seed, "case": cases, "platform": platform.platform(), "max_bytes": args.max_bytes, "timeout": args.timeout, "memory_mib": args.memory_mib, "elapsed_seconds": time.monotonic() - started, "command": command}
                minimum = save_failure(source, kind, output, args.artifacts, metadata,
                    lambda text: invoke(command, text, directory, args.timeout, args.memory_mib)[0] == kind, args.shrink_seconds)
                print(f"{kind}: saved {minimum}; replay with --replay {minimum}", flush=True)
                return 1
        print(f"passed: {cases} inputs in {time.monotonic() - started:.2f}s", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
