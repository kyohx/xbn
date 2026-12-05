#!/usr/bin/env python3
"""Keep unchanged CI build inputs alongside the restored Windows Cargo outputs."""

import os
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]


def sync_sources(root, destination):
    paths = subprocess.check_output(
        ["git", "ls-files", "--cached", "-z"], cwd=root).decode("utf-8").split("\0")
    files = {}
    for name in filter(None, paths):
        relative = Path(name)
        if relative.is_absolute() or ".." in relative.parts:
            raise ValueError(f"Invalid tracked path: {name}")
        source = root / relative
        if source.is_symlink():
            raise ValueError(f"Symlink build inputs are unsupported: {name}")
        if source.is_file():
            files[relative] = source
    if not files:
        raise ValueError("No tracked build inputs")
    destination.mkdir(parents=True, exist_ok=True)
    # Delete inputs removed in the new checkout, including obsolete modules.
    for path in sorted(destination.rglob("*"), key=lambda p: len(p.parts), reverse=True):
        if path.is_symlink() or (path.is_file() and path.relative_to(destination) not in files):
            path.unlink()
        elif path.is_dir() and not any(path.iterdir()):
            path.rmdir()
    changed = 0
    for relative, source in files.items():
        output = destination / relative
        content = source.read_bytes()
        if output.is_file() and output.read_bytes() == content:
            continue
        output.parent.mkdir(parents=True, exist_ok=True)
        # Do not copy checkout timestamps: changed contents must become newer.
        output.write_bytes(content)
        changed += 1
    print(f"Cached build sources: {len(files)} files, {changed} updated", flush=True)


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
