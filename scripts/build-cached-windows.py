#!/usr/bin/env python3
"""Keep unchanged CI build inputs alongside the restored Windows Cargo outputs."""

import os
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]


from build_cache import sync_sources


def main():
    root = ROOT.resolve()
    target = Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    if root.is_relative_to(target):
        raise ValueError("CARGO_TARGET_DIR must not contain the checkout")
    source = target / "source"
    sync_sources(root, source)
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    subprocess.run([sys.executable, str(source / "scripts/build-local.py")],
                   cwd=source, env=env, check=True)


if __name__ == "__main__":
    main()
