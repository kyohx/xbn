#!/usr/bin/env python3
"""Generate .xbn.lib system_imports from a publisher's linked arm64 Mach-O probe.

No probe code is executed. Without SYMBOL arguments, include every bound C
symbol. If the probe includes unrelated code, explicitly select the symbols
reachable from the library ABI. Use Mach-O spellings, including the leading _.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess


def xcrun(*args):
    return subprocess.check_output(("xcrun", *args), text=True, env={**os.environ, "LC_ALL": "C"})


def imports(probe, selected):
    if xcrun("lipo", "-archs", probe).split() != ["arm64"]:
        raise ValueError("the probe must be a thin macOS arm64 executable")
    owners = {}
    for line in xcrun("otool", "-L", probe).splitlines()[1:]:
        match = re.fullmatch(r"\s*(\S+) \(compatibility version [\d.]+, current version [\d.]+\)", line)
        if not match:
            raise ValueError(f"unrecognized library: {line}")
        path = match[1]
        # nm shows a library's short name. Do not guess when it is ambiguous.
        name = Path(path).name.split(".", 1)[0]
        if name in owners:
            raise ValueError(f"ambiguous library: {name}")
        owners[name] = path
    by_install_name = {}
    found = set()
    for line in xcrun("nm", "-m", "-u", probe).splitlines():
        match = re.fullmatch(r"\s*\(undefined\) (weak )?external (\S+)(?: \(from ([^()]+)\))?", line)
        if not match:
            raise ValueError(f"unrecognized symbol: {line}")
        weak, symbol, owner = match.groups()
        if symbol == "dyld_stub_binder" or selected and symbol not in selected:
            continue
        if weak or owner not in owners:
            raise ValueError(f"weak or unbound import is not supported: {symbol}")
        path = owners[owner]
        if not (re.fullmatch(r"/usr/lib/lib[A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)*\.dylib", path)
                or re.fullmatch(r"/System/Library/Frameworks/([A-Za-z0-9_]+)\.framework/Versions/[A-Z]/\1", path)):
            raise ValueError(f"not a public system library: {path}")
        by_install_name.setdefault(path, []).append(symbol)
        found.add(symbol)
    if missing := selected - found:
        raise ValueError(f"probe has no resolved imports for: {', '.join(sorted(missing))}")
    return {"aarch64-apple-darwin": [
        {"install_name": path, "symbols": sorted(symbols)} for path, symbols in sorted(by_install_name.items())
    ]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("probe", type=Path)
    parser.add_argument("symbols", nargs="*")
    args = parser.parse_args()
    try:
        result = imports(args.probe.resolve(strict=True), set(args.symbols))
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
