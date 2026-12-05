"""Build the x86-64 Windows distribution using an MSVC host and MinGW-w64 GCC."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HOST = "x86_64-pc-windows-msvc"
TARGET = "x86_64-pc-windows-gnu"


def capture(args, **kwargs):
    return subprocess.check_output(args, text=True, **kwargs)


def bundle_manifest(files, sequence, directory):
    directory.mkdir(parents=True, exist_ok=True)

    def digest(path):
        with path.open("rb") as stream:
            return hashlib.file_digest(stream, "sha256").digest()

    for name, source in files.items():
        output = directory / name
        # Compare bytes even when the toolchain's size and mtime are unchanged.
        if output.is_file() and digest(output) == digest(source):
            continue
        # A changed input gets a new timestamp, independent of its source mtime.
        shutil.copyfile(source, output)
    literal = lambda value: json.dumps(value, ensure_ascii=False)
    entries = [f"({literal(name)}, include_bytes!({literal((directory / name).as_posix())}))"
               for name in sorted(files)]
    content = ("const FILES: &[(&str, &[u8])] = &[\n" + ",\n".join(entries)
               + "\n];\nconst LINK_INPUTS: &[&str] = &[" +
               ", ".join(map(literal, sequence)) + "];\n").encode("utf-8")
    manifest = directory / "bundle.rs"
    if not manifest.is_file() or manifest.read_bytes() != content:
        manifest.write_bytes(content)
    return manifest


def link_inputs(gcc, runtime, libs, scratch):
    # Let the GCC driver select the CRT, compiler support and Windows imports.
    # Trace the actual files so the installed compiler needs no search paths.
    source = scratch / "main.c"
    source.write_text("extern void xb_print_int(long long);\n"
                      "int main(void) { xb_print_int(30); return 0; }\n")
    probe = scratch / "program.obj"
    subprocess.run([gcc, "-c", source, "-o", probe], check=True)
    trace = capture([gcc, "-static", "-Wl,-t", "-o", scratch / "probe.exe",
                     probe, runtime, *libs], cwd=scratch)
    inputs = []
    for line in trace.splitlines():
        path = Path(line.strip())
        if not path.is_absolute():
            path = scratch / path
        if not path.is_file():
            raise ValueError(f"Unrecognized linker input: {line}")
        inputs.append(path.resolve())
    if probe.resolve() not in inputs or runtime.resolve() not in inputs:
        raise ValueError("Incomplete MinGW linker trace")
    return inputs, probe


def linker_payload(linker, gcc):
    # Include transitive non-system DLLs imported by the MinGW LLD build.
    system = Path(os.environ["SystemRoot"]) / "System32"
    directories = [linker.parent]
    objdump = gcc.with_name("objdump.exe")
    files = {}
    pending = [linker]
    while pending:
        path = pending.pop()
        key = path.name.lower()
        if key in files:
            continue
        files[key] = path
        imports = re.findall(r"DLL Name:\s*(\S+)", capture([objdump, "-p", path]), re.I)
        for name in imports:
            found = next((d / name for d in directories if (d / name).is_file()), None)
            if found:
                pending.append(found)
            elif not (name.lower().startswith(("api-ms-", "ext-ms-"))
                      or (system / name).is_file() and not name.lower().startswith(
                          ("vcruntime", "msvcp", "concrt"))):
                raise FileNotFoundError(f"Linker dependency: {name}")
    return files


def main():
    root = Path(__file__).resolve().parents[1]
    os.chdir(root)
    if sys.platform != "win32" or f"host: {HOST}" not in capture(["rustc", "-vV"]):
        raise SystemExit(f"Build with the {HOST} Rust toolchain on Windows")
    gcc = Path(shutil.which("gcc") or "").resolve()
    if capture([gcc, "-dumpmachine"]).strip() != "x86_64-w64-mingw32":
        raise SystemExit("Put the x86-64 MinGW-w64 GCC bin directory on PATH")
    linker = gcc.with_name("ld.lld.exe")
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve()
    dest = target / "standalone"
    dest.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, CC_x86_64_pc_windows_gnu=str(gcc),
               AR_x86_64_pc_windows_gnu=str(gcc.with_name("ar.exe")))
    result = subprocess.run(["cargo", "rustc", "--locked", "--release", "--target", TARGET,
                             "-p", "xb-runtime", "--", "--print", "native-static-libs"],
                            env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    print(result.stdout)
    result.check_returncode()
    libs = re.search(r"^note: native-static-libs: (.+)$", result.stdout, re.M).group(1).split()
    runtime = target / TARGET / "release" / "libxb_runtime.a"
    with tempfile.TemporaryDirectory(dir=dest) as tmp:
        scratch = Path(tmp)
        inputs, probe = link_inputs(gcc, runtime, libs, scratch)
        files = linker_payload(linker, gcc)
        names = {}
        for path in inputs:
            if path != probe and path not in names:
                name = path.name.lower()
                if name in files:
                    raise ValueError(f"Conflicting bundle inputs: {name}")
                files[name] = path
                names[path] = name
        sequence = [names.get(path, "program.obj") for path in inputs]
        manifest = bundle_manifest(files, sequence, target / "standalone-inputs")
        env["XBN_WINDOWS_BUNDLE"] = str(manifest)
        # Keep the compiler independent of the Visual C++ redistributable.
        env["CARGO_ENCODED_RUSTFLAGS"] = "-Ctarget-feature=+crt-static"
        subprocess.run(["cargo", "build", "--locked", "--release", "--target", HOST,
                        "-p", "xbn"], env=env, check=True)
        shutil.copyfile(target / HOST / "release" / "xbn.exe", scratch / "xbn.exe")
        os.replace(scratch / "xbn.exe", dest / "xbn.exe")
    print(dest / "xbn.exe")


if __name__ == "__main__":
    main()
