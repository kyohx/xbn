"""ThinLTO the complete Rust runtime without internalizing the SDK's standard-library ABI.

The intermediate dylib gives lld an open-world export policy. Only its native
object files are archived; no dylib or bitcode tool is required on user machines.
"""

import os
from pathlib import Path
import shlex
import struct
import subprocess
import sys
import tempfile

MACHO64 = b"\xcf\xfa\xed\xfe"
BITCODE = (b"BC\xc0\xde", b"\xde\xc0\x17\x0b")


def macho(data):
    """Read embedded rustc bitcode and external definitions of a thin 64-bit Mach-O."""
    if data[:4] != MACHO64:
        raise ValueError("expected a native 64-bit Mach-O object")
    u32 = lambda offset: struct.unpack_from("<I", data, offset)[0]
    commands = u32(16)
    offset = 32
    bitcode, exports, symbols = None, set(), None
    sections = [b""]
    for _ in range(commands):
        cmd, size = struct.unpack_from("<II", data, offset)
        if cmd == 0x19:  # LC_SEGMENT_64
            for i in range(u32(offset + 64)):
                p = offset + 72 + 80 * i
                names = [data[k:k+16].rstrip(b"\0") for k in (p, p+16)]
                sections.append(names[0])
                if names == [b"__bitcode", b"__LLVM"]:
                    count, start = struct.unpack_from("<QI", data, p + 40)
                    if count > 1:
                        bitcode = data[start:start+count]
        if cmd == 2:  # LC_SYMTAB
            symbols = struct.unpack_from("<IIII", data, offset + 8)
        offset += size
    if symbols:
        sym, n, strings, _ = symbols
        for i in range(n):
            name, typ, section, desc, value = struct.unpack_from("<IBBHQ", data, sym + 16*i)
            # N_EXT, exclude debug and undefined references; include common.
            if typ & 1 and not typ & 0xe0 and ((typ & 0xe) in (2, 10, 14) or value):
                start = strings + name
                symbol = data[start:data.index(b"\0", start)]
                # Preserve weak/private binding and thread-local vs normal storage.
                exports.add((symbol, typ & 0x1e, desc & 0x80,
                             sections[section].startswith(b"__thread")))
    return bitcode, exports


def run(*cmd, **kw):
    subprocess.run(cmd, check=True, **kw)


def package(archive, output, linker, minimum, sdk, sdkroot, system_flags):
    with tempfile.TemporaryDirectory(prefix="macos-runtime-", dir=output.parent) as work:
        work = Path(work)
        listing = subprocess.check_output(["xcrun", "ar", "-t", archive], text=True).splitlines()
        listing = [s for s in listing if s not in ("__.SYMDEF", "__.SYMDEF SORTED", "__.SYMDEF_64", "__.SYMDEF_64 SORTED")]
        # This is the trusted Cargo-produced BSD archive, not an .xbn.lib input.
        if not listing or len(set(listing)) != len(listing) or any(Path(s).name != s for s in listing):
            raise ValueError("ambiguous Cargo staticlib member names")
        run("xcrun", "ar", "-x", archive, cwd=work)
        inputs, native, expected = [], [], set()
        optimized_std = False
        for name in listing:
            data = (work / name).read_bytes()
            if data.startswith(BITCODE):
                if not name.endswith(".rcgu.o"):
                    raise ValueError(f"non-Rust LLVM input {name}; compile C dependencies with -fno-lto")
            else:
                bitcode, exports = macho(data)
                expected.update(exports)
                # Some compiler_builtins use private/weak target-specific helpers.
                # Preserve their canonical machine objects (including all aliases).
                if bitcode and not name.startswith("compiler_builtins-"):
                    if not bitcode.startswith(BITCODE):
                        raise ValueError(f"invalid embedded Rust LLVM bitcode: {name}")
                    optimized_std |= name.startswith("std-")
                    name += ".bc"
                    (work / name).write_bytes(bitcode)
                else:
                    native.append(name)
            inputs.append(name)
        if not optimized_std:
            raise ValueError("Rust standard library has no optimization bitcode")
        run(linker, "-flavor", "darwin", "-dylib", "-arch", "arm64",
            "-platform_version", "macos", minimum, sdk, "-syslibroot", sdkroot,
            *inputs, *shlex.split(system_flags), "-lSystem", "-object_path_lto", "optimized",
            "-o", "build-only.dylib", cwd=work)
        optimized = sorted((work / "optimized").glob("*.o"))
        if not optimized:
            raise ValueError("linker produced no native ThinLTO objects")
        members = [p.relative_to(work) for p in optimized] + native
        actual = set().union(*(macho((work / p).read_bytes())[1] for p in members))
        missing = sorted(expected - actual)
        if missing:
            raise ValueError(f"ThinLTO removed {len(missing)} externally defined symbol(s): {missing[:3]}")
        temp = work / "libxb_runtime.a"
        run("xcrun", "ar", "-crs", temp, *members, cwd=work, env={**os.environ, "ZERO_AR_DATE": "1"})
        temp.replace(output)


if __name__ == "__main__":
    src, dest, *args = sys.argv[1:]
    package(Path(src).resolve(), Path(dest).resolve(), *args)
