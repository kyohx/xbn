"""Preserve unchanged build inputs without copying checkout timestamps."""

import argparse
import os
from pathlib import Path
import stat
import subprocess


def update_file(source, destination):
    """Compare bytes, including for equal-sized files with identical mtimes."""
    content = source.read_bytes()
    if destination.is_file() and not destination.is_symlink() and destination.read_bytes() == content:
        return False
    if destination.is_symlink():
        destination.unlink()
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_bytes(content)
    return True


def sync_sources(root, destination, file_list=None):
    # Linux containers cannot read the host worktree's .git directory. The host
    # supplies the same NUL-delimited Git index list through a read-only mount.
    listing = (file_list.read_bytes() if file_list else subprocess.check_output(
        ["git", "ls-files", "--cached", "-z"], cwd=root))
    files = {}
    for name in filter(None, listing.decode("utf-8").split("\0")):
        relative = Path(name)
        if relative.is_absolute() or ".." in relative.parts or relative == Path("."):
            raise ValueError(f"Invalid tracked path: {name}")
        source = root / relative
        if any((root / part).is_symlink() for part in (relative, *relative.parents)):
            raise ValueError(f"Symlink build inputs are unsupported: {name}")
        if source.is_file():
            files[relative] = source
    if not files:
        raise ValueError("No tracked build inputs")
    if destination.is_symlink():
        raise ValueError("Cached source directory must not be a symlink")
    destination.mkdir(parents=True, exist_ok=True)
    for path in sorted(destination.rglob("*"), key=lambda p: len(p.parts), reverse=True):
        if path.is_symlink() or (path.is_file() and path.relative_to(destination) not in files):
            path.unlink()
        elif path.is_dir() and not any(path.iterdir()):
            path.rmdir()
    changed = 0
    for relative, source in files.items():
        output = destination / relative
        changed += update_file(source, output)
        # POSIX scripts retain executable permissions; do not copy source times.
        if os.name != "nt":
            output.chmod(stat.S_IMODE(source.stat().st_mode))
    print(f"Cached build sources: {len(files)} files, {changed} updated", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    changed = update_file(args.source, args.destination)
    print(f"Bundle input: {'updated' if changed else 'unchanged'}", flush=True)


if __name__ == "__main__":
    main()
