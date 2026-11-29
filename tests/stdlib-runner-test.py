#!/usr/bin/env python3
"""Check smoke-runner failures and cleanup using real portable subprocesses."""

import importlib.util
from pathlib import Path
import sys
import tempfile
import time
import unittest


SPEC = importlib.util.spec_from_file_location("stdlib_smoke", Path(__file__).with_name("stdlib-smoke.py"))
SMOKE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SMOKE)


class SmokeRunnerTest(unittest.TestCase):
    def test_binary_io_environment_and_nonzero_expected_status(self):
        code = "import os,sys; sys.stdout.buffer.write(sys.stdin.buffer.read()); sys.stderr.buffer.write(os.environ['XBN_RUNNER_TEST'].encode()); sys.exit(7)"
        SMOKE.run([sys.executable, "-c", code], stdin=b"\x00\xff\r\n", stdout=b"\x00\xff\r\n",
                  stderr=b"value", status=7, env={"XBN_RUNNER_TEST": "value"})

    def test_output_diagnostic_and_exit_status_mismatches_fail(self):
        for code in ["print('unexpected')", "import sys; sys.stderr.write('unexpected')", "raise SystemExit(9)"]:
            with self.subTest(code=code), self.assertRaises(AssertionError):
                SMOKE.run([sys.executable, "-c", code])

    def test_timeout_stops_descendants(self):
        with tempfile.TemporaryDirectory(prefix="xbn runner ") as directory:
            marker = Path(directory) / "heartbeat"
            child = "import pathlib,sys,time\np=pathlib.Path(sys.argv[1])\nwhile True:\n p.write_text(str(time.monotonic()))\n time.sleep(0.02)"
            parent = "import subprocess,sys,time; subprocess.Popen([sys.executable, '-c', sys.argv[1], sys.argv[2]]); time.sleep(60)"
            with self.assertRaisesRegex(AssertionError, "Timed out"):
                SMOKE.run([sys.executable, "-c", parent, child, marker], timeout=2)
            before = marker.read_bytes()
            time.sleep(0.15)
            self.assertEqual(marker.read_bytes(), before, "A descendant survived the timeout")

    def test_server_startup_failure_is_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            with self.assertRaisesRegex(AssertionError, "HTTP server exited"):
                with SMOKE.http_server(work, work / "missing.pem", work / "missing.key"):
                    self.fail("Server started without a certificate")


if __name__ == "__main__":
    unittest.main()
