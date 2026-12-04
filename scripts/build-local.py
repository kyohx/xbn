#!/usr/bin/env python3
"""Build a compiler with its linker and runtime on macOS ARM64 or Windows x64."""

import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

if sys.version_info < (3, 11):
    raise SystemExit("Python 3.11 or newer is required. Install it and run this script again.")
import tomllib


ROOT = Path(__file__).resolve().parents[1]


def require_tool(name, instructions, env):
    path = shutil.which(name, path=env.get("PATH", ""))
    if not path:
        raise RuntimeError(f"Missing {name}. {instructions}")
    return path


def capture(command, env):
    return subprocess.check_output(command, env=env, cwd=ROOT, text=True).strip()


def prepare_macos(env):
    require_tool("sh", "Restore /bin to PATH.", env)
    require_tool("codesign", "Restore /usr/bin to PATH.", env)
    xcrun = require_tool("xcrun", "Install Xcode Command Line Tools: xcode-select --install", env)
    try:
        sdk = capture([xcrun, "--sdk", "macosx", "--show-sdk-path"], env)
        capture([xcrun, "--sdk", "macosx", "--find", "clang"], env)
        if not Path(sdk).is_dir():
            raise RuntimeError(f"macOS SDK directory does not exist: {sdk}")
    except subprocess.CalledProcessError as error:
        raise RuntimeError("Select a working Xcode or Command Line Tools installation with xcode-select.") from error
    sysroot = Path(capture(["rustc", "--print", "sysroot"], env))
    for path in (sysroot / "lib/rustlib/aarch64-apple-darwin/bin/rust-lld",
                 sysroot / "lib/libLLVM.dylib"):
        if not path.is_file():
            raise RuntimeError(f"Missing {path}. Reinstall the Rust toolchain pinned in rust-toolchain.toml.")
    # The existing bundle builder invokes python3 by name.
    env["PATH"] = str(Path(sys.executable).parent) + os.pathsep + env.get("PATH", "")
    require_tool("python3", "Put Python 3.11 or newer on PATH.", env)


def prepare_windows(env):
    candidates = []
    if env.get("MSYS_ROOT"):
        candidates.append(Path(env["MSYS_ROOT"]) / "ucrt64/bin")
    gcc = shutil.which("gcc", path=env.get("PATH", ""))
    if gcc:
        candidates.append(Path(gcc).parent)
    candidates.append(Path("C:/msys64/ucrt64/bin"))
    for directory in candidates:
        if all((directory / name).is_file() for name in ("gcc.exe", "ar.exe", "objdump.exe", "ld.lld.exe")):
            if capture([str(directory / "gcc.exe"), "-dumpmachine"], env) == "x86_64-w64-mingw32":
                env["PATH"] = str(directory) + os.pathsep + env.get("PATH", "")
                break
    else:
        raise RuntimeError("Install MSYS2 UCRT64 packages mingw-w64-ucrt-x86_64-gcc and "
                           "mingw-w64-ucrt-x86_64-lld. Set MSYS_ROOT to your MSYS2 directory "
                           "if it is not C:\\msys64, or put its ucrt64\\bin on PATH.")

    target = "x86_64-pc-windows-gnu"
    libraries = Path(capture(["rustc", "--print", "target-libdir", "--target", target], env))
    if not any(libraries.glob("libstd-*.rlib")):
        rustup = require_tool("rustup", f"Install Rust with rustup, then add the {target} target.", env)
        subprocess.run([rustup, "target", "add", target], env=env, cwd=ROOT, check=True)

    # Cargo locates MSVC without requiring a Developer PowerShell session.
    # Link a small host program to verify both MSVC and the Windows SDK.
    with tempfile.TemporaryDirectory(prefix="xbn-toolchain-") as temporary:
        source = Path(temporary) / "probe.rs"
        source.write_text("fn main() {}\n", encoding="utf-8")
        try:
            subprocess.run(["rustc", "--crate-name", "xbn_toolchain_probe", "--target",
                            "x86_64-pc-windows-msvc", str(source), "-o",
                            str(source.with_suffix(".exe"))], env=env, cwd=ROOT, check=True)
        except subprocess.CalledProcessError as error:
            raise RuntimeError("MSVC/Windows SDK link check failed. Install Visual Studio Build Tools "
                               "with Desktop development with C++ and the Windows SDK.") from error


def main():
    system, machine = sys.platform, platform.machine().lower()
    if system == "darwin" and machine == "arm64":
        host, builder = "aarch64-apple-darwin", "build-macos-standalone.sh"
    elif system == "win32" and machine in ("amd64", "x86_64"):
        host, builder = "x86_64-pc-windows-msvc", "build-windows-standalone.py"
    else:
        raise RuntimeError(f"Unsupported platform: {system}/{machine}. Use macOS ARM64 "
                           "(Apple Silicon, without Rosetta) or Windows x86-64.")
    env = dict(os.environ)
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    for name in ("rustc", "cargo"):
        require_tool(name, f"Install the {host} Rust {channel} toolchain with rustup and add it to PATH.", env)
    if capture(["rustc", "--version"], env).split()[1] != channel:
        raise RuntimeError(f"Use Rust {channel}, as pinned in rust-toolchain.toml.")
    if f"host: {host}" not in capture(["rustc", "-vV"], env).splitlines():
        raise RuntimeError(f"Use the {host} Rust {channel} host toolchain.")
    if system == "darwin":
        prepare_macos(env)
        command = ["sh", str(ROOT / "scripts" / builder)]
    else:
        prepare_windows(env)
        command = [sys.executable, str(ROOT / "scripts" / builder)]
    subprocess.run(command, cwd=ROOT, env=env, check=True)
    target = Path(env.get("CARGO_TARGET_DIR", "target"))
    if not target.is_absolute():
        target = ROOT / target
    binary = target / "standalone" / ("xbn.exe" if system == "win32" else "xbn")
    if not binary.is_file():
        raise RuntimeError(f"Build completed without the expected binary: {binary}")
    print(f"Built compiler with bundled linker and runtime: {binary}", flush=True)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        print(f"Build command failed (exit {error.returncode}): {error.cmd}", file=sys.stderr)
        sys.exit(error.returncode if error.returncode > 0 else 1)
    except (OSError, RuntimeError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
