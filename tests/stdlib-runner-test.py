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
import os
import subprocess
import socket
from types import SimpleNamespace
from unittest.mock import Mock, patch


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

    def test_standard_library_batch_preserves_each_fixture_and_report(self):
        array = SMOKE.FIXTURES / "m7/test_array_order.xbn"
        header = "==================== test session starts ===================="
        files = {
            "test_base64.xbn": (4, 17),
            "test_math.xbn": (5, 39),
            "test_regex_matches.xbn": (4, 56),
            "test_string_operations.xbn": (3, 69),
            "test_system_sleep.xbn": (3, 82),
            "test_url.xbn": (4, 100),
        }
        with tempfile.TemporaryDirectory(prefix="xbn batch 日本語 ") as directory:
            staged = []

            def verify(command, *, stdout):
                self.assertEqual(command[:2], ["xbn", "test"])
                path = command[2]
                if path == array:
                    self.assertEqual(stdout, (
                        f"{header}\ncollected 3 items\n{array} ... [100%]\n"
                        "3 passed, 0 failed, 0 errors\n").encode("utf-8"))
                else:
                    staged.append(path)
                    self.assertEqual({p.name for p in path.iterdir()}, set(files))
                    lines = [header, "collected 23 items"]
                    for name, (count, percent) in files.items():
                        fixture = path / name
                        self.assertEqual(fixture.read_bytes(), (SMOKE.STDLIB / name).read_bytes())
                        lines.append(f"{fixture} {'.' * count} [{percent:>3}%]")
                    lines.append("23 passed, 0 failed, 0 errors")
                    self.assertEqual(stdout, ("\n".join(lines) + "\n").encode("utf-8"))

            with patch.object(SMOKE, "run", side_effect=verify) as checked:
                SMOKE.standard_library_tests("xbn", Path(directory))
            self.assertEqual(checked.call_count, 2)
            self.assertEqual(len(staged), 1)
            self.assertFalse(staged[0].exists())

    def test_standard_library_batch_failure_removes_staged_files(self):
        with tempfile.TemporaryDirectory(prefix="xbn batch failure ") as directory:
            staged = []

            def verify(command, *, stdout):
                if command[2].is_dir():
                    staged.append(command[2])
                    raise AssertionError("batch failed")

            with patch.object(SMOKE, "run", side_effect=verify) as checked:
                with self.assertRaisesRegex(AssertionError, "batch failed"):
                    SMOKE.standard_library_tests("xbn", Path(directory))
            self.assertEqual(checked.call_count, 2)
            self.assertEqual(len(staged), 1)
            self.assertFalse(staged[0].exists())

    def test_exit_matrix_reuses_only_the_build_not_the_process_or_assertions(self):
        source = SMOKE.FIXTURES / "m8/exit-now.xbn"
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            cli = ["xbn", "run", source, "--"]
            program = work / ("exit-now.exe" if os.name == "nt" else "exit-now")

            def matrix(build_once, external_runtime=False):
                with patch.dict(os.environ), patch.object(SMOKE, "run") as checked:
                    os.environ.pop("XBN_RUNTIME", None)
                    if external_runtime:
                        os.environ["XBN_RUNTIME"] = "custom runtime"
                    SMOKE.system_exit("xbn", work, build_once=build_once)
                return [(c.args[0], c.kwargs) for c in checked.call_args_list]

            baseline = matrix(False)
            self.assertEqual(matrix(True, external_runtime=True), baseline)
            candidate = matrix(True)
            self.assertEqual(candidate[0], baseline[0])  # ContextManager via CLI.
            custom = SMOKE.FIXTURES / "m8/context-exit.xbn"
            context = work / ("context-exit.exe" if os.name == "nt" else "context-exit.bin")
            self.assertEqual(candidate[1], (["xbn", "build", custom, "-o", context], {}))
            for (old, old_checks), (new, new_checks) in zip(baseline[1:3], candidate[2:4]):
                self.assertEqual(new, [context, *old[4:]])
                self.assertEqual(new_checks, old_checks)
            self.assertEqual(candidate[4], (["xbn", "build", source, "-o", program], {}))
            self.assertEqual(len(baseline[3:]), 18)
            self.assertEqual(len(candidate[5:]), 18)
            propagated = []
            for (old, old_checks), (new, new_checks) in zip(baseline[3:], candidate[5:]):
                self.assertEqual(old[:4], cli)
                self.assertEqual(new_checks, old_checks)
                if new[:4] == cli:
                    propagated.append((new[4], new_checks.get("status", 0)))
                    self.assertEqual(new, old)
                else:
                    self.assertEqual(new, [program, *old[4:]])
            self.assertEqual(propagated, [("immediate", 0), ("immediate", 12), ("immediate", 255)])

    def test_failed_exit_fixture_build_prevents_all_cases_from_running(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ), \
             patch.object(SMOKE, "run", side_effect=[b"", b"", b"", b"", AssertionError("build failed")]) as checked:
            os.environ.pop("XBN_RUNTIME", None)
            with self.assertRaisesRegex(AssertionError, "build failed"):
                SMOKE.system_exit("xbn", Path(directory), build_once=True)
            self.assertEqual(checked.call_count, 5)
            self.assertEqual(checked.call_args.args[0][1], "build")

    def test_repeated_program_uses_one_private_build_or_run(self):
        source = Path("source with 日本語.xbn")
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            with patch.object(SMOKE, "run") as checked:
                self.assertEqual(SMOKE.prepare_program("xbn", source, work),
                                 ["xbn", "run", source, "--"])
                checked.assert_not_called()
                binary = work / (source.stem + (".exe" if os.name == "nt" else ".bin"))
                self.assertEqual(SMOKE.prepare_program("xbn", source, work, build_once=True), [binary])
                checked.assert_called_once_with(["xbn", "build", source, "-o", binary])
            if os.name == "posix":
                with patch.object(SMOKE, "run") as checked:
                    runtime = work / "lib runtime.a"
                    self.assertEqual(SMOKE.prepare_program(
                        "xbn", source, work, native_runtime=runtime,
                        native_libs="-Wl,--gc-sections -framework Security"), [binary])
                    obj = binary.with_suffix(".o")
                    self.assertEqual([call.args[0] for call in checked.call_args_list], [
                        ["xbn", "build", "--emit=obj", source, "-o", obj],
                        ["cc", obj, runtime, "-Wl,--gc-sections", "-framework", "Security", "-o", binary],
                    ])
                with patch.object(SMOKE, "run", side_effect=AssertionError("failed")) as checked:
                    with self.assertRaisesRegex(AssertionError, "failed"):
                        SMOKE.prepare_program("xbn", source, work, native_runtime=runtime)
                    self.assertEqual(checked.call_count, 1)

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

    def test_loopback_fixture_starts_without_reverse_dns(self):
        fixture_path = Path(__file__).parent / "fixtures/smoke/m9/http-server.py"
        spec = importlib.util.spec_from_file_location("http_fixture", fixture_path)
        fixture = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(fixture)
        with patch.object(socket, "getfqdn", side_effect=AssertionError("Unexpected reverse DNS")):
            with fixture.server() as server:
                self.assertEqual(server.server_name, "127.0.0.1")
                self.assertGreater(server.server_port, 0)

    def test_server_startup_failure_is_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            with self.assertRaisesRegex(AssertionError, "HTTP server exited"):
                with SMOKE.http_server(work, work / "missing.pem", work / "missing.key"):
                    self.fail("Server started without a certificate")


class ProcessHelperTest(unittest.TestCase):
    ARGUMENTS = ["two words", 'quote"inside', "trailing\\", "", "日本語", "'; & literal"]

    def run_helper(self, optimization, *, mode="arguments", arguments=None, stdin=b"INPUT\x00\xff", changes=None):
        environment = os.environ.copy()
        environment.pop("PYTHONOPTIMIZE", None)
        environment.pop("XBN_STDLIB_MISSING", None)
        environment.update(XBN_STDLIB_VALUE="child-value", XBN_STDLIB_EMPTY="", PYTHONDONTWRITEBYTECODE="1")
        if optimization == "environment":
            environment["PYTHONOPTIMIZE"] = "1"
        for name, value in (changes or {}).items():
            if value is None:
                environment.pop(name, None)
            else:
                environment[name] = value
        flags = ["-O"] if optimization == "flag" else []
        command = [sys.executable, "-B", *flags, SMOKE.STDLIB / "process-helper.py", mode]
        command.extend(self.ARGUMENTS if arguments is None else arguments)
        return subprocess.run(command, input=stdin, capture_output=True, env=environment, timeout=10, check=False)

    def test_valid_arguments_and_eof_under_all_optimization_modes(self):
        for optimization in ["normal", "flag", "environment"]:
            with self.subTest(optimization=optimization):
                result = self.run_helper(optimization)
                self.assertEqual((result.returncode, result.stdout, result.stderr), (7, "引数と環境変数".encode(), b"error"))
                eof = self.run_helper(optimization, mode="eof", arguments=[], stdin=b"")
                self.assertEqual((eof.returncode, eof.stdout, eof.stderr), (0, b"", b""))

    def test_invalid_arguments_environment_and_stdin_are_always_rejected(self):
        cases = [
            {"arguments": ["wrong argument", *self.ARGUMENTS[1:]]},
            {"changes": {"XBN_STDLIB_VALUE": "wrong value"}},
            {"changes": {"XBN_STDLIB_VALUE": None}},
            {"changes": {"XBN_STDLIB_MISSING": "present"}},
            {"changes": {"XBN_STDLIB_EMPTY": "not empty"}},
            {"changes": {"XBN_STDLIB_EMPTY": None}},
            {"stdin": b"wrong input"},
            {"mode": "eof", "arguments": [], "stdin": b"not EOF"},
        ]
        for optimization in ["normal", "flag", "environment"]:
            for case in cases:
                with self.subTest(optimization=optimization, case=case):
                    result = self.run_helper(optimization, **case)
                    self.assertEqual(result.returncode, 1)
                    self.assertEqual(result.stdout, b"")
                    self.assertIn(b"AssertionError:", result.stderr)


class CleanupDiagnosticsTest(unittest.TestCase):
    @contextlib.contextmanager
    def process_with_failed_cleanup(self, platform):
        process = Mock(pid=12345)
        process.poll.return_value = None
        process.wait.side_effect = SMOKE.subprocess.TimeoutExpired(["child"], 10)
        fake_os = SimpleNamespace(name=platform, environ={**SMOKE.os.environ, "SystemRoot": "/fake/windows"}, killpg=Mock())
        with patch.object(SMOKE, "os", fake_os), patch.object(SMOKE, "signal", SimpleNamespace(SIGKILL=9)), \
             patch.object(SMOKE, "spawn", return_value=process), \
             patch.object(SMOKE.subprocess, "run") as taskkill:
            yield process, taskkill

    def test_timeout_diagnostic_survives_wait_and_output_collection_failures(self):
        for platform in ["posix", "nt"]:
            for drain_fails in [False, True]:
                with self.subTest(platform=platform, drain_fails=drain_fails), self.process_with_failed_cleanup(platform) as (process, _):
                    original = SMOKE.subprocess.TimeoutExpired(["child"], 0.1, output=b"partial stdout", stderr=b"partial stderr")
                    drain = SMOKE.subprocess.TimeoutExpired(["child"], 10) if drain_fails else (original.output, original.stderr)
                    process.communicate.side_effect = [original, drain]
                    with self.assertRaisesRegex(AssertionError, "Timed out after 0.1s") as caught:
                        SMOKE.run(["child"], timeout=0.1)
                    self.assertIs(caught.exception.__cause__, original)
                    self.assertIn("partial stdout", str(caught.exception))
                    self.assertIn("partial stderr", str(caught.exception))
                    self.assertIn("Process cleanup failed", caught.exception.__notes__[0])
                    self.assertEqual(len(caught.exception.__notes__), 2 if drain_fails else 1)

    def test_taskkill_timeout_preserves_the_original_failure(self):
        with self.process_with_failed_cleanup("nt") as (process, taskkill):
            original = AssertionError("original process failure")
            process.communicate.side_effect = original
            taskkill.side_effect = SMOKE.subprocess.TimeoutExpired(["taskkill"], 10)
            with self.assertRaises(AssertionError) as caught:
                SMOKE.run(["child"])
            self.assertIs(caught.exception, original)
            self.assertIn("taskkill", original.__notes__[0])

    def test_other_process_failure_survives_cleanup_io_error(self):
        for platform in ["posix", "nt"]:
            with self.subTest(platform=platform), self.process_with_failed_cleanup(platform) as (process, _):
                original = ValueError("original process failure")
                process.communicate.side_effect = original
                process.wait.side_effect = PermissionError("cleanup failure")
                with self.assertRaises(ValueError) as caught:
                    SMOKE.run(["child"])
                self.assertIs(caught.exception, original)
                self.assertIn("cleanup failure", original.__notes__[0])

    def test_server_cleanup_preserves_body_failure_and_fails_on_its_own(self):
        for platform in ["posix", "nt"]:
            for body_fails in [False, True]:
                with self.subTest(platform=platform, body_fails=body_fails), tempfile.TemporaryDirectory() as directory, \
                     self.process_with_failed_cleanup(platform):
                    work = Path(directory)
                    (work / "ports").write_text("1234 2345\n")
                    original = AssertionError("original server test failure")
                    expected = AssertionError if body_fails else SMOKE.subprocess.TimeoutExpired
                    with self.assertRaises(expected) as caught:
                        with SMOKE.http_server(work, "unused.pem", "unused.key"):
                            if body_fails:
                                raise original
                    if body_fails:
                        self.assertIs(caught.exception, original)
                        self.assertIn("Process cleanup failed", original.__notes__[0])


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
