#!/usr/bin/env python3
"""Supervise Windows TLS setup and cleanup independently from test processes."""

import argparse
import ctypes
import importlib.util
import os
import shutil
from pathlib import Path
import sys
import tempfile


TESTS = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("stdlib_smoke", TESTS / "stdlib-smoke.py")
SMOKE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SMOKE)


def certificate_step(pwsh, work, action):
    timeout = 30 if action == "Prepare" else 15
    print(f"TLS {action}: starting (limit {timeout}s)", flush=True)
    output = SMOKE.run([pwsh, "-NoProfile", "-NonInteractive", "-File", TESTS / "windows-tls.ps1",
                        "-Action", action, "-Directory", work], stdout=None, timeout=timeout)
    print(output.decode("utf-8").rstrip(), flush=True)


def run_suite(xbn, pwsh, work):
    trust_attempted = False
    try:
        certificate_step(pwsh, work, "Prepare")
        with SMOKE.http_server(work, work / "leaf.pem", work / "leaf.key") as urls:
            SMOKE.fixture(xbn, SMOKE.STDLIB / "http-untrusted.xbn", urls[1] + "/empty", stdout=b"untrusted\n")
            # Cleanup must also run if Trust is killed after it modified the store.
            trust_attempted = True
            certificate_step(pwsh, work, "Trust")
            SMOKE.windows_native(xbn, work)
            SMOKE.standard_library(xbn, work, *urls, build_exit_once=True)
    finally:
        if trust_attempted:
            certificate_step(pwsh, work, "Cleanup")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xbn", required=True, type=Path)
    parser.add_argument("--pwsh", required=True, type=Path)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Windows smoke tests require Windows")
    if not ctypes.windll.shell32.IsUserAnAdmin():
        parser.error("Run Windows smoke tests in an elevated PowerShell session")
    for name in list(os.environ):
        if name.upper() in {"HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "SSL_CERT_DIR", "SSL_CERT_FILE", "TZ"}:
            del os.environ[name]
    with tempfile.TemporaryDirectory(prefix="xbn 日本語 smoke ") as directory:
        run_suite(args.xbn.resolve(strict=True), args.pwsh.resolve(strict=True), Path(directory))
    # The no-tools invocation removes Cargo from PATH; use the distribution
    # subset there, while the development compiler runs the full thread suite.
    thread_args = [sys.executable, TESTS / "thread-integration.py", args.xbn.resolve(strict=True)]
    if shutil.which("cargo") is None:
        thread_args.extend(["--standalone", "--shared-tcp"])
    else:
        thread_args.extend(["--network", "--build-once"])
    SMOKE.run(thread_args, stdout=None, timeout=600)
    # Run examples once with the development compiler, not again in the no-tools suite.
    if shutil.which("cargo") is not None:
        output = SMOKE.run([sys.executable, TESTS / "examples-smoke.py", args.xbn.resolve(strict=True), "--build-once"],
                           stdout=None, timeout=600)
        print(output.decode("utf-8").rstrip(), flush=True)
    print("Windows standard library smoke tests passed", flush=True)


if __name__ == "__main__":
    main()
