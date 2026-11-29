#!/usr/bin/env python3
"""Check smoke-runner failures and cleanup using real portable subprocesses."""

import importlib.util
import contextlib
import io
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import patch


SPEC = importlib.util.spec_from_file_location("stdlib_smoke", Path(__file__).with_name("stdlib-smoke.py"))
SMOKE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SMOKE)
WINDOWS_SPEC = importlib.util.spec_from_file_location("windows_smoke", Path(__file__).with_name("windows-smoke.py"))
WINDOWS = importlib.util.module_from_spec(WINDOWS_SPEC)
WINDOWS_SPEC.loader.exec_module(WINDOWS)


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


class WindowsCleanupTest(unittest.TestCase):
    def test_stalled_trust_process_is_killed_then_cleanup_process_runs(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            marker = work / "certificate-actions"
            real_run = WINDOWS.SMOKE.run

            def helper(command, **kwargs):
                action = command[command.index("-Action") + 1]
                if action == "Trust":
                    command = [sys.executable, "-c", "import time; time.sleep(60)"]
                    kwargs["timeout"] = 0.2
                else:
                    code = "import pathlib,sys; p=pathlib.Path(sys.argv[1]); p.open('a').write(sys.argv[2]+'\\n')"
                    command = [sys.executable, "-c", code, marker, action]
                return real_run(command, **kwargs)

            with patch.object(WINDOWS.SMOKE, "run", side_effect=helper), \
                 patch.object(WINDOWS.SMOKE, "http_server") as server, \
                 patch.object(WINDOWS.SMOKE, "fixture"), contextlib.redirect_stdout(io.StringIO()):
                server.return_value.__enter__.return_value = ("http://local", "https://local", "https://wrong")
                with self.assertRaisesRegex(AssertionError, "Timed out"):
                    WINDOWS.run_suite("xbn", "pwsh", work)
            self.assertEqual(marker.read_text(), "Prepare\nCleanup\n")

    def test_cleanup_after_success_failed_test_and_partial_trust_timeout(self):
        for failure in [None, "Trust", "test"]:
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                actions = []

                def certificate_step(pwsh, work, action):
                    actions.append(action)
                    if action == failure:
                        raise AssertionError("Trust timed out after changing the store")

                with patch.object(WINDOWS, "certificate_step", side_effect=certificate_step), \
                     patch.object(WINDOWS.SMOKE, "http_server") as server, \
                     patch.object(WINDOWS.SMOKE, "fixture"), \
                     patch.object(WINDOWS.SMOKE, "windows_native"), \
                     patch.object(WINDOWS.SMOKE, "standard_library") as tests:
                    server.return_value.__enter__.return_value = ("http://local", "https://local", "https://wrong")
                    if failure == "test":
                        tests.side_effect = AssertionError("Test failed")
                    if failure:
                        with self.assertRaises(AssertionError):
                            WINDOWS.run_suite("xbn", "pwsh", Path(directory))
                    else:
                        WINDOWS.run_suite("xbn", "pwsh", Path(directory))
                self.assertEqual(actions, ["Prepare", "Trust", "Cleanup"])

    def test_certificate_processes_have_deadlines_and_disable_powershell_prompts(self):
        for action, timeout in [("Prepare", 30), ("Trust", 15), ("Cleanup", 15)]:
            with self.subTest(action=action), patch.object(WINDOWS.SMOKE, "run", return_value=b"done\n") as run, \
                 contextlib.redirect_stdout(io.StringIO()):
                WINDOWS.certificate_step("pwsh", Path("work"), action)
                self.assertEqual(run.call_args.kwargs["timeout"], timeout)
                self.assertIn("-NonInteractive", run.call_args.args[0])


if __name__ == "__main__":
    unittest.main()
