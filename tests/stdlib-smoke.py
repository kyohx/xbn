#!/usr/bin/env python3
"""Run shared standard-library fixtures with binary I/O and bounded subprocesses."""

import argparse
from contextlib import contextmanager
import datetime
import os
from pathlib import Path
import re
import signal
import shlex
import struct
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/fixtures/smoke"
STDLIB = FIXTURES / "m9"


def spawn(command, **kwargs):
    options = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt" else {"start_new_session": True}
    return subprocess.Popen([str(arg) for arg in command], **options, **kwargs)


def stop_tree(process, *, primary_error=None):
    try:
        if os.name == "nt":
            # Use an absolute OS tool path: standalone tests remove tools from PATH.
            taskkill = Path(os.environ["SystemRoot"]) / "System32/taskkill.exe"
            subprocess.run([str(taskkill), "/PID", str(process.pid), "/T", "/F"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10, check=False)
        else:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        process.wait(timeout=10)
    except (OSError, subprocess.TimeoutExpired) as cleanup_error:
        if primary_error is None:
            raise
        primary_error.add_note(f"Process cleanup failed: {cleanup_error}")


def run(command, *, stdin=b"", stdout=b"", stderr=b"", status=0, env=None, timeout=60):
    environment = os.environ.copy()
    if env:
        for name, value in env.items():
            if value is None:
                environment.pop(name, None)
            else:
                environment[name] = value
    process = spawn(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=environment)
    try:
        actual_out, actual_err = process.communicate(stdin, timeout=timeout)
    except subprocess.TimeoutExpired as error:
        failure = AssertionError()
        actual_out, actual_err = error.output or b"", error.stderr or b""
        stop_tree(process, primary_error=failure)
        try:
            actual_out, actual_err = process.communicate(timeout=10)
        except (OSError, subprocess.TimeoutExpired) as cleanup_error:
            actual_out = getattr(cleanup_error, "output", None) or actual_out
            actual_err = getattr(cleanup_error, "stderr", None) or actual_err
            failure.add_note(f"Process output collection failed: {cleanup_error}")
        failure.args = (f"Timed out after {timeout}s: {command}\nstdout={actual_out!r}\nstderr={actual_err!r}",)
        raise failure from error
    except BaseException as error:
        stop_tree(process, primary_error=error)
        raise
    if process.returncode != status or (stdout is not None and actual_out != stdout) or actual_err != stderr:
        raise AssertionError(f"Command: {command}\nstatus={process.returncode}, expected={status}"
                             f"\nstdout={actual_out!r}, expected={stdout!r}\nstderr={actual_err!r}, expected={stderr!r}")
    return actual_out


@contextmanager
def http_server(work, cert, key):
    ports = work / "ports"
    log = work / "http-server.log"
    with log.open("wb") as output:
        process = spawn([sys.executable, STDLIB / "http-server.py", ports, cert, key],
                        stdout=output, stderr=subprocess.STDOUT)
        primary_error = None
        try:
            deadline = time.monotonic() + 10
            while True:
                if process.poll() is not None:
                    raise AssertionError(f"HTTP server exited: {log.read_text(encoding='utf-8', errors='replace')}")
                if ports.exists():
                    values = ports.read_text(encoding="utf-8").split()
                    if len(values) == 2:
                        http, tls = map(int, values)
                        break
                if time.monotonic() >= deadline:
                    raise AssertionError(f"HTTP server readiness timed out: {log.read_text(encoding='utf-8', errors='replace')}")
                time.sleep(0.05)
            yield f"http://127.0.0.1:{http}", f"https://localhost:{tls}", f"https://127.0.0.1:{tls}"
        except BaseException as error:
            primary_error = error
            raise
        finally:
            if process.poll() is None:
                stop_tree(process, primary_error=primary_error)


def fixture(xbn, path, *args, **kwargs):
    print(f"  {path.name}", flush=True)
    return run([xbn, "run", path, "--", *args], **kwargs)


def prepare_program(xbn, source, work, *, build_once=False, native_runtime=None, native_libs=""):
    """Reuse only a fixture's executable; every case starts a fresh process.

    Unix development smoke tests already link emitted objects against the
    track-allocations runtime. The same linker inputs are supplied explicitly
    here; standalone and Windows builds instead exercise the CLI's build path.
    Fixtures with separately published libraries must use the CLI.
    """
    if native_runtime is None and not build_once:
        return [xbn, "run", source, "--"]
    exe = work / (source.stem + (".exe" if os.name == "nt" else ".bin"))
    if native_runtime is not None:
        if os.name != "posix":
            raise ValueError("native smoke linker inputs are only supported on Unix")
        obj = exe.with_suffix(".o")
        run([xbn, "build", "--emit=obj", source, "-o", obj])
        run(["cc", obj, native_runtime, *shlex.split(native_libs), "-o", exe])
    else:
        run([xbn, "build", source, "-o", exe])
    return [exe]


def add_program_options(parser):
    parser.add_argument("--build-once", action="store_true",
                        help="compile an executable once per repeated fixture")
    parser.add_argument("--native-runtime", type=lambda p: Path(p).resolve(),
                        help="Unix smoke runtime archive for repeated fixture links")
    parser.add_argument("--native-libs", default="",
                        help="Unix smoke runtime's native static link flags")


def program_options(args):
    if args.native_runtime is not None and "XBN_RUNTIME" in os.environ:
        # The run command intentionally uses the caller's runtime override.
        return {}
    return dict(build_once=args.build_once, native_runtime=args.native_runtime,
                native_libs=args.native_libs)


def windows_native(xbn, work):
    import tomllib

    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    run([xbn, "--version"], stdout=f"XBN v{version}\n".encode())
    hello = work / "hello sample.xbn"
    hello.write_bytes((ROOT / "examples/hello.xbn").read_bytes())
    run([xbn, "build", "--emit=obj", hello])
    if struct.unpack_from("<H", hello.with_suffix(".obj").read_bytes())[0] != 0x8664:
        raise AssertionError("Expected an x86-64 COFF object")
    executable = hello.with_suffix(".exe")
    run([xbn, "build", hello])
    run([executable], stdout=b"30\n")
    run([xbn, "build", hello, "-o", executable])
    run([executable], stdout=b"30\n")
    fixture(xbn, FIXTURES / "windows/native.xbn", "two words", stdout=b"9 80 99\ncaught\ntwo words\n")
    fixture(xbn, FIXTURES / "m8/optimization-observability.xbn",
            stdout=b"true true\ntrue\ntrue true true true\ntrue true\n2 1 2\n3 4\n9 17\n")
    fixture(xbn, FIXTURES / "m8/exit.xbn", status=23, stdout=b"inner\nouter\n")
    source = work / "with input.txt"
    source.write_bytes(b"with test\r\n")
    fixture(xbn, FIXTURES / "m8/with.xbn", source, status=23, stdout=b"closed on exit\n")
    source.write_bytes(b"ABCDEFGHIJ")
    fixture(xbn, FIXTURES / "m8/stream.xbn", source, status=23,
            stdout=b"lazy file error\ncleanup error\nclosed on exit\n")
    summary = run([xbn, "test", "--quiet", FIXTURES], stdout=None, timeout=180)
    if not re.fullmatch(rb"[1-9][0-9]* passed, 0 failed, 0 errors\n", summary):
        raise AssertionError(f"Unexpected test summary: {summary!r}")


def system_exit(xbn, work, *, build_once=False):
    custom = FIXTURES / "m8/context-exit.xbn"
    entered = b"enter 1\nenter 2\n"
    ended = entered + b"exit 2\nexit 1\n"
    fixture(xbn, custom, "normal", status=12, stdout=ended)
    context = prepare_program(xbn, custom, work,
                              build_once=build_once and "XBN_RUNTIME" not in os.environ)
    run([*context, "now"], status=12, stdout=entered)
    run([*context, "cancel"], stdout=ended + b"caught\n")
    source = FIXTURES / "m8/exit-now.xbn"
    cli = [xbn, "run", source, "--"]
    runtime = cli
    print("  exit-now.xbn: exit cases", flush=True)
    if build_once and "XBN_RUNTIME" not in os.environ:
        # Use a suite-private executable, never another job's executable or runtime.
        executable = work / ("exit-now.exe" if os.name == "nt" else "exit-now")
        started = time.monotonic()
        run([xbn, "build", source, "-o", executable])
        runtime = [executable]
        print(f"  exit-now.xbn: build {time.monotonic() - started:.3f}s", flush=True)

    def run_case(command, mode, code, **checks):
        started = time.monotonic()
        run([*command, mode, code, source], **checks)
        action = "run" if command == cli else "execute"
        print(f"  exit-now.xbn: {action} {mode} {code} {time.monotonic() - started:.3f}s", flush=True)

    cleanup = b"inner\nouter true\n"
    caught = b"inner\ncaught\nouter true\ncontinued\n"
    for mode in ("named", "positional"):
        run_case(runtime, mode, "12", status=12)
    for code in (0, 12, 255):
        for mode, output in (("omitted", b"code\n" + cleanup),
                             ("normal", b"code\nnow\n" + cleanup),
                             ("immediate", b"code\nnow\n")):
            # Keep CLI forwarding of every valid status, including the upper boundary.
            command = cli if mode == "immediate" else runtime
            run_case(command, mode, code, status=code, stdout=output)
    for code in (-1, 256):
        for mode in ("normal", "immediate"):
            run_case(runtime, mode, code, stdout=b"code\nnow\n" + caught)
    for mode, code, output in (("cancel", 12, b"code\nnow\n"), ("throw", 12, b"code\nnow\n"),
                               ("immediate", "invalid", b"code\n")):
        run_case(runtime, mode, code, stdout=output + caught)


def files_lines(xbn, work):
    root = work / "line fixtures"
    root.mkdir()
    # A late invalid byte and a large sparse tail must never be read on break.
    # Place a newline before the sparse tail to avoid a huge line allocation
    # in broken implementations that incorrectly advance one extra time.
    with (root / "large").open("wb") as out:
        out.write(b"first\n\xff\n")
        out.truncate(64 * 1024 * 1024)
    (root / "long").write_bytes(b"a" * 8191 + "日".encode() + b"z" * 65536 + b"\r\n")
    links = "links"
    try:
        (root / "link").symlink_to("source")
        (root / "dangling").symlink_to("missing")
        (root / "directory-link").symlink_to(root, target_is_directory=True)
    except OSError:
        if os.name != "nt":
            raise
        links = "no-links"  # Windows may require a privilege to create test symlinks.
    denied = "no-denied"
    blocked = root / "blocked"
    blocked.touch()
    if os.name == "posix":
        blocked.chmod(0)
        if not os.access(blocked, os.R_OK):
            denied = "denied"
    original, alternate = "case-source", "Case-source"
    (root / original).write_bytes(b"keep")
    aliases = (root / alternate).exists()  # Probe this directory, not the OS.
    try:
        fixture(xbn, STDLIB / "files-lines.xbn", root, links, denied, "alias" if aliases else "distinct")
        expected = original if aliases else alternate
        assert [name for name in os.listdir(root) if name in (original, alternate)] == [expected]
        assert (root / expected).read_bytes() == b"keep"
    finally:
        blocked.chmod(0o600)


def test_report(suites):
    total = sum(count for _, count in suites)
    lines = ["==================== test session starts ====================",
             f"collected {total} items"]
    completed = 0
    for path, count in sorted(suites):
        completed += count
        lines.append(f"{path} {'.' * count} [{completed * 100 // total:>3}%]")
    lines.append(f"{total} passed, 0 failed, 0 errors")
    return ("\n".join(lines) + "\n").encode("utf-8")


def standard_library_tests(xbn, work):
    # Keep a single-file CLI test, and check its complete report as well.
    array = FIXTURES / "m7/test_array_order.xbn"
    started = time.monotonic()
    run([xbn, "test", array], stdout=test_report([(array, 3)]))
    print(f"  standard library test single: {time.monotonic() - started:.3f}s", flush=True)

    # These fixtures only import standard modules. Stage exactly these files
    # so one directory test reuses the bundled linker without hiding a skipped
    # fixture or a missing test function behind a successful overall status.
    fixtures = (
        ("test_string_operations.xbn", 3),
        ("test_math.xbn", 5),
        ("test_regex_matches.xbn", 4),
        ("test_system_sleep.xbn", 3),
        ("test_base64.xbn", 4),
        ("test_url.xbn", 4),
    )
    with tempfile.TemporaryDirectory(prefix="stdlib tests ", dir=work) as directory:
        suites = [(Path(directory) / name, count) for name, count in fixtures]
        for path, _ in suites:
            path.write_bytes((STDLIB / path.name).read_bytes())
        started = time.monotonic()
        run([xbn, "test", Path(directory)], stdout=test_report(suites))
        print(f"  standard library test batch: {time.monotonic() - started:.3f}s", flush=True)


def standard_library(xbn, work, http, tls, wrong_host, *, build_exit_once=False):
    standard_library_tests(xbn, work)
    files_lines(xbn, work)
    system_exit(xbn, work, build_once=build_exit_once)
    fixture(xbn, STDLIB / "numeric-format.xbn", stdout=(STDLIB / "numeric-format.out").read_bytes())
    for data in [b"\r\nhello\r\nfinal", b"\nhello\nfinal"]:
        fixture(xbn, STDLIB / "console.xbn", stdin=data, stdout=b"prompt>\nhello\nfinal\nnull\nEOF\n")
    fixture(xbn, STDLIB / "console-invalid-utf8.xbn", stdin=b"\xff\nvalid\n", stdout=b"invalid UTF-8\nvalid\n")
    (work / "bulk").write_bytes(b"i" * 262144)
    fixture(xbn, STDLIB / "files-process-portable.xbn", work, sys.executable, STDLIB / "process-helper.py")
    expected = (STDLIB / "datetime-json-regex.out").read_bytes()
    utc = datetime.datetime(2026, 12, 1, 10, 30, tzinfo=datetime.timezone.utc)
    local = datetime.datetime(2026, 12, 1, 10, 30).astimezone()
    times = f"{utc.astimezone():%H:%M} {local.astimezone(datetime.timezone.utc):%H:%M}"
    print(f"  local timezone: {local.tzname()} ({times})", flush=True)
    fixture(xbn, STDLIB / "datetime-json-regex.xbn", stdout=expected.replace(b"19:30 01:30", times.encode()))
    typed_json = STDLIB / "typed-json"
    fixture(xbn, typed_json / "main.xbn", stdout=(typed_json / "expected.out").read_bytes())
    fixture(xbn, STDLIB / "net-loopback.xbn", stdout=(STDLIB / "net-loopback.out").read_bytes())
    fixture(xbn, STDLIB / "http-untrusted.xbn", wrong_host + "/empty", stdout=b"untrusted\n")
    fixture(xbn, STDLIB / "http-client.xbn", http, tls, stdout=(STDLIB / "http-client.out").read_bytes())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xbn", required=True, type=Path)
    parser.add_argument("--tls-cert", required=True, type=Path)
    parser.add_argument("--tls-key", required=True, type=Path)
    parser.add_argument("--untrusted-only", action="store_true")
    parser.add_argument("--windows-native", action="store_true")
    args = parser.parse_args()
    xbn = args.xbn.resolve(strict=True)
    # Match the existing Linux fixture isolation without relying on host proxies.
    for name in list(os.environ):
        if name.upper() in {"HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "SSL_CERT_DIR"}:
            del os.environ[name]
    with tempfile.TemporaryDirectory(prefix="xbn 日本語 smoke ") as directory:
        work = Path(directory)
        with http_server(work, args.tls_cert.resolve(), args.tls_key.resolve()) as urls:
            if args.untrusted_only:
                fixture(xbn, STDLIB / "http-untrusted.xbn", urls[1] + "/empty", stdout=b"untrusted\n")
            else:
                if args.windows_native:
                    windows_native(xbn, work)
                standard_library(xbn, work, *urls, build_exit_once=args.windows_native)
    print("Standard library smoke tests passed", flush=True)


if __name__ == "__main__":
    main()
