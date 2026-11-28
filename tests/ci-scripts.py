#!/usr/bin/env python3
"""Exercise CI failure paths without compiling Rust or starting sccache."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class CiScriptsTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="xbn-ci-tests-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.env = dict(os.environ)
        self.env.update(
            PATH=f"{self.bin}:{os.environ['PATH']}",
            XBN_CI_TIMINGS=str(self.root / "phases.tsv"),
        )

    def executable(self, name, body):
        path = self.bin / name
        path.write_text("#!/bin/sh\nset -eu\n" + body)
        path.chmod(0o755)

    def copy(self, relative):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / relative, path)
        return path

    def run_script(self, path):
        return subprocess.run(
            ["/bin/sh", str(path)], cwd=self.root, env=self.env,
            capture_output=True, text=True,
        )

    def test_timing_output_failure_preserves_phase_status(self):
        self.copy("scripts/ci-timing.sh")
        metrics = self.root / "phases.tsv"
        destinations = {
            "unset": None,
            "file": metrics,
            "directory": self.root,
            "missing-parent": self.root / "missing" / "phases.tsv",
            "closed-stderr": metrics,
        }
        if Path("/dev/full").exists():
            destinations["full-device"] = Path("/dev/full")
        script = self.root / "timing.sh"
        for mode in ("wrapped", "direct"):
            for name, destination in destinations.items():
                for status in (0, 23):
                    with self.subTest(mode=mode, destination=name, phase=status):
                        metrics.unlink(missing_ok=True)
                        self.env.pop("XBN_CI_TIMINGS", None)
                        if destination is not None:
                            self.env["XBN_CI_TIMINGS"] = str(destination)
                        self.env["PHASE_STATUS"] = str(status)
                        body = "set -eu\n. ./scripts/ci-timing.sh\n"
                        if name == "closed-stderr":
                            body += "exec 2>&-\n"
                        if mode == "wrapped":
                            body += 'xbn_time probe /bin/sh -c \'exit "$PHASE_STATUS"\'\n'
                        else:
                            body += 'xbn_record_timing probe "$(date +%s)" "$PHASE_STATUS"\n'
                        script.write_text(body + "printf continued\n")
                        result = self.run_script(script)
                        expected = status if mode == "wrapped" else 0
                        self.assertEqual(result.returncode, expected, result.stderr)
                        self.assertEqual(result.stdout, "continued" if expected == 0 else "")
                        if destination == metrics:
                            rows = [line.split("\t") for line in metrics.read_text().splitlines()]
                            self.assertEqual(len(rows), 1)
                            self.assertEqual(rows[0][0], "probe")
                            self.assertEqual(int(rows[0][2]), status)

    def test_sccache_cleanup_preserves_test_status(self):
        script = self.copy("scripts/test-linux.sh")
        self.copy("scripts/ci-timing.sh")
        # Adapt only the container mount path; exercise the actual runner flow.
        script.write_text(script.read_text().replace("/source/", f"{self.root}/"))
        self.executable("sh", "exit 0\n")
        self.executable("python3", "exit 0\n")
        self.executable("cargo", 'exit "$TEST_STATUS"\n')
        self.executable("sccache", '''
printf '%s\n' "$1" >> "$CALLS"
case "$1" in
    --show-stats) exit "$SHOW_STATUS" ;;
    --stop-server) exit "$STOP_STATUS" ;;
esac
''')
        calls = self.root / "calls"
        self.env.update(RUSTC_WRAPPER="/usr/local/bin/sccache", CALLS=str(calls))
        for status in (0, 23):
            for show in (0, 7):
                for stop in (0, 9):
                    with self.subTest(tests=status, stats=show, stop=stop):
                        calls.write_text("")
                        self.env.update(
                            TEST_STATUS=str(status), SHOW_STATUS=str(show),
                            STOP_STATUS=str(stop),
                        )
                        result = self.run_script(script)
                        self.assertEqual(result.returncode, status, result.stderr)
                        self.assertEqual(
                            calls.read_text().splitlines(),
                            ["--show-stats", "--stop-server"],
                        )

    def test_failed_smoke_phase_records_status_and_stops(self):
        script = self.copy("tests/smoke.sh")
        self.copy("scripts/ci-timing.sh")
        # The command before the marker must stop this sourced file on failure.
        (self.root / "tests/check-smoke.sh").write_text('''
/bin/sh -c 'exit "$CHECK_STATUS"'
printf 'continued\n' > "$CHECK_MARKER"
''')
        self.executable("uname", "printf 'Linux\\n'\n")
        self.executable("cargo", '''
case "$1" in
    build) exit "$COMPILER_STATUS" ;;
    rustc)
        printf 'note: native-static-libs: -lc\n'
        exit "$RUNTIME_STATUS"
        ;;
esac
''')
        target = self.root / "retained target"
        (target / "release").mkdir(parents=True)
        compiler = target / "release/xbn"
        compiler.write_text('#!/bin/sh\nexit "$EXECUTION_STATUS"\n')
        compiler.chmod(0o755)
        temporary = self.root / "temporary tests"
        temporary.mkdir()
        marker = self.root / "check-marker"
        self.env.update(
            XBN_SMOKE_TARGET_DIR=str(target), TMPDIR=str(temporary),
            CHECK_MARKER=str(marker),
        )
        phases = [
            "Smoke compiler build", "Smoke check tests",
            "Smoke runtime build", "Smoke execution tests",
        ]
        for index, variable in enumerate((
            "COMPILER_STATUS", "CHECK_STATUS", "RUNTIME_STATUS", "EXECUTION_STATUS",
        )):
            with self.subTest(phase=phases[index]):
                status = (17, 13, 19, 29)[index]
                self.env.update(
                    COMPILER_STATUS="0", CHECK_STATUS="0",
                    RUNTIME_STATUS="0", EXECUTION_STATUS="0",
                )
                self.env[variable] = str(status)
                metrics = Path(self.env["XBN_CI_TIMINGS"])
                metrics.unlink(missing_ok=True)
                marker.unlink(missing_ok=True)
                result = self.run_script(script)
                self.assertEqual(result.returncode, status, result.stderr)
                rows = [line.split("\t") for line in metrics.read_text().splitlines()]
                self.assertEqual([row[0] for row in rows], phases[:index + 1])
                self.assertEqual([int(row[2]) for row in rows], [0] * index + [status])
                self.assertTrue(all(int(row[1]) >= 0 for row in rows))
                self.assertEqual(marker.exists(), index > 1)
                self.assertEqual(list(temporary.iterdir()), [])
                self.assertTrue(compiler.exists(), "cleanup removed retained artifacts")


if __name__ == "__main__":
    unittest.main()
