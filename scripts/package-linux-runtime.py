#!/usr/bin/env python3
"""Reuse a combined Linux runtime only when all generator inputs still match."""

import argparse
import hashlib
import json
import os
import sys
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def materialize(output, inputs, settings, producer):
    identity = {"settings": settings, "inputs": {str(p): digest(p) for p in inputs}}
    stamp = output.with_suffix(".json")
    try:
        previous = json.loads(stamp.read_text())
        if previous["identity"] == identity and previous["output"] == digest(output):
            print("Combined runtime: reused (all input and output hashes match)", flush=True)
            return False
    except (OSError, ValueError, KeyError, TypeError):
        pass
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".runtime-", dir=output.parent) as temporary:
        generated = Path(temporary) / output.name
        producer(generated)
        metadata = Path(temporary) / "identity.json"
        metadata.write_text(json.dumps({"identity": identity, "output": digest(generated)}, sort_keys=True))
        generated.replace(output)
        metadata.replace(stamp)
    print("Combined runtime: rebuilt", flush=True)
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sysroot", required=True, type=Path)
    parser.add_argument("--target", required=True)
    parser.add_argument("--linker", required=True, type=Path)
    parser.add_argument("--runtime", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    startup = Path("crates/runtime/src/startup.rs").resolve()
    rustc = args.sysroot / "bin/rustc"
    strip = Path(shutil.which("strip") or "missing-strip").resolve()
    # Include the actual compiler and its dynamic libraries, target standard
    # library (including self-contained CRT objects), and external tool bytes.
    libraries = args.sysroot / "lib/rustlib" / args.target / "lib"
    inputs = [Path(__file__).resolve(), startup, rustc, args.linker, strip, args.runtime]
    inputs += sorted(p for p in libraries.rglob("*") if p.is_file())
    inputs += sorted(p for p in (args.sysroot / "lib").iterdir() if p.is_file())
    inputs += sorted(p for p in (args.linker.parent.parent / "codegen-backends").rglob("*") if p.is_file())
    settings = [args.target, "edition=2024", "emit=obj", "O", "linker-plugin-lto", "gnu-r", "whole-archive", "strip-debug"]

    def timed(phase, command):
        started = time.monotonic()
        status = 0
        try:
            subprocess.run(command, check=True)
        except subprocess.CalledProcessError as error:
            status = error.returncode
            raise
        except OSError:
            status = 127
            raise
        finally:
            elapsed = time.monotonic() - started
            print(f"XBN timing: {phase} = {elapsed:.0f}s (exit {status})", flush=True)
            # Reporting must never hide a successful or failed generator.
            if path := os.environ.get("XBN_CI_TIMINGS"):
                try:
                    with open(path, "a") as output:
                        output.write(f"{phase}\t{elapsed:.3f}\t{status}\n")
                except OSError as error:
                    print(f"::warning::Runtime timing unavailable: {error}", file=sys.stderr)

    def produce(output):
        bitcode = output.with_suffix(".bc")
        timed("Standalone startup generation", [str(rustc), "--target", args.target, "--edition", "2024",
              "--emit", "obj", "-O", "-C", "linker-plugin-lto", str(startup), "-o", str(bitcode)])
        timed("Standalone runtime combination", [str(args.linker), "-flavor", "gnu", "-r", "-o", str(output),
              str(bitcode), "--whole-archive", str(args.runtime), "--no-whole-archive"])
        subprocess.run([str(strip), "--strip-debug", str(output)], check=True)

    started = time.monotonic()
    materialize(args.output, inputs, settings, produce)
    print(f"Combined runtime validation and generation: {time.monotonic() - started:.3f}s", flush=True)


if __name__ == "__main__":
    main()
