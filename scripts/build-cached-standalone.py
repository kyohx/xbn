#!/usr/bin/env python3
"""Build Linux/macOS standalone outputs from persistent, validated inputs."""

import os
from pathlib import Path
import subprocess
import sys
import time

from build_cache import sync_sources


ROOT = Path(__file__).resolve().parents[1]


def main():
    root = ROOT.resolve()
    target = Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    if root.is_relative_to(target) or target.is_relative_to(root):
        raise ValueError("CARGO_TARGET_DIR must be outside the checkout")
    started = time.monotonic()
    source = target / "source"
    listing = os.environ.get("XBN_TRACKED_FILES")
    sync_sources(root, source, Path(listing) if listing else None)
    print(f"Standalone source preparation: {time.monotonic() - started:.3f}s", flush=True)
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    if sys.platform == "linux":
        command = ["sh", str(source / "scripts/build-linux-standalone.sh")]
    elif sys.platform == "darwin":
        command = [sys.executable, str(source / "scripts/build-local.py")]
    else:
        raise ValueError(f"Unsupported standalone cache platform: {sys.platform}")
    subprocess.run(command, cwd=source, env=env, check=True)


if __name__ == "__main__":
    main()
