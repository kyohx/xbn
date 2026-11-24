"""Pack the linker, runtime, and system library stubs into a Mach-O section."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


def xcrun(*args):
    return subprocess.check_output(
        ("xcrun", *args), text=True, env={**os.environ, "LC_ALL": "C"}
    )


def system_stubs(probe, arch):
    libraries = {}
    for line in xcrun("otool", "-L", probe).splitlines()[1:]:
        match = re.fullmatch(
            r"\s*(/(?:usr/lib|System/Library)/\S+) "
            r"\(compatibility version ([\d.]+), current version ([\d.]+)\)",
            line,
        )
        if not match:
            raise ValueError(f"unexpected system library: {line}")
        install_name, compatibility, current = match.groups()
        name = Path(install_name).name.split(".", 1)[0]
        if name in libraries:
            raise ValueError(f"ambiguous system library name: {name}")
        libraries[name] = (install_name, compatibility, current, set())

    for line in xcrun("nm", "-m", "-u", probe).splitlines():
        match = re.fullmatch(
            r"\s*\(undefined\) (?:weak )?external (\S+) \(from ([^()]+)\)", line
        )
        if not match or match[2] not in libraries:
            raise ValueError(f"unresolved or unexpected reference: {line}")
        libraries[match[2]][3].add(match[1])

    # LLD may use lazy binding even if the SDK linker used chained fixups.
    libraries["libSystem"][3].add("dyld_stub_binder")
    for install_name, compatibility, current, symbols in libraries.values():
        yield (
            "--- !tapi-tbd\n"
            "tbd-version: 4\n"
            f"targets: [ {arch}-macos ]\n"
            f"install-name: {json.dumps(install_name)}\n"
            f"current-version: {current}\n"
            f"compatibility-version: {compatibility}\n"
            "exports:\n"
            f"  - targets: [ {arch}-macos ]\n"
            f"    symbols: {json.dumps(sorted(symbols))}\n"
            "...\n"
        ).encode()


def field(output, data):
    output.write(f"{len(data):020d}".encode())
    output.write(data)


def main():
    arch, minimum, sdk, probe, linker, llvm, runtime, section = sys.argv[1:]
    stubs = list(system_stubs(probe, arch))
    with open(section, "wb") as output:
        output.write(b"XBN-MACOS-BUNDLE-v1")
        field(output, minimum.encode())
        field(output, sdk.encode())
        for path in (linker, llvm, runtime):
            with open(path, "rb") as source:
                output.write(f"{os.fstat(source.fileno()).st_size:020d}".encode())
                shutil.copyfileobj(source, output)
        for stub in stubs:
            field(output, stub)


if __name__ == "__main__":
    main()
