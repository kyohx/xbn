#!/usr/bin/env python3
"""Exercise CI failure paths without compiling Rust or starting sccache."""

import os
import contextlib
import importlib.util
import io
import json
import re
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import urllib.error


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("ci_cache", ROOT / "scripts/ci-cache.py")
CACHE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CACHE)


class CachePolicyTest(unittest.TestCase):
    def test_compatible_changes_keep_restore_prefix_but_publish_new_results(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ["Cargo.toml", "rust-toolchain.toml", "compose.yaml"]:
                shutil.copyfile(ROOT / name, root / name)
            original = CACHE.identities(root, "arm64", "image-one", "a" * 40)
            manifest = (root / "Cargo.toml").read_text()
            version_change = re.sub(r'(?m)^version = "[^"]+"', 'version = "0.0.0-cache-probe"', manifest, count=1)
            self.assertNotEqual(manifest, version_change)
            for name, content in [
                ("source.rs", "fn changed() {}"),
                ("Cargo.lock", "new dependency resolution"),
                ("Cargo.toml", version_change),
                ("tests/smoke.sh", "new assertions"),
                ("crates/xbn/Cargo.toml", '[dependencies]\nnew-package = "1.0"'),
            ]:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
                changed = CACHE.identities(root, "arm64", "image-one", "b" * 40)
                for kind in ["rust", "smoke"]:
                    self.assertEqual(original[kind + "-prefix"], changed[kind + "-prefix"], name)
                    self.assertNotEqual(original[kind + "-key"], changed[kind + "-key"], name)
            self.assertEqual(changed, CACHE.identities(root, "arm64", "image-one", "b" * 40))
            self.assertNotEqual(changed["rust-prefix"], CACHE.identities(root, "amd64", "image-one", "b" * 40)["rust-prefix"])
            self.assertNotEqual(changed["rust-prefix"], CACHE.identities(root, "arm64", "image-two", "b" * 40)["rust-prefix"])
            for name in ["rust-toolchain.toml", "compose.yaml", "Cargo.toml"]:
                path = root / name
                saved = path.read_text()
                path.write_text(saved.replace('lto = "thin"', 'lto = "fat"') if name == "Cargo.toml" else saved + "\n# image/toolchain configuration changed\n")
                self.assertNotEqual(changed["rust-prefix"], CACHE.identities(root, "arm64", "image-one", "b" * 40)["rust-prefix"], name)
                path.write_text(saved)

    @staticmethod
    def entry(number, ref="refs/heads/main", arch="arm64", kind="rust"):
        prefix = f"linux-v3-{arch}-sccache-0.20.0-" if kind == "rust" else f"linux-smoke-v2-{arch}-release-track-allocations-"
        return {"id": number, "ref": ref, "key": prefix + str(number),
                "created_at": f"2026-11-28T12:00:{number:02d}Z", "size_in_bytes": 100}

    def test_pruning_keeps_published_snapshot_and_newest_fallback(self):
        entries = [self.entry(i) for i in range(1, 6)]
        entries += [self.entry(6, arch="amd64"), self.entry(7, kind="smoke"),
                    self.entry(8, ref="refs/pull/10/merge")]
        protected = {entries[2]["key"]}  # A slower job may publish after a newer one.
        self.assertEqual(set(CACHE.prune_candidates(entries, "refs/heads/main", protected, set())), {1, 2, 4})
        self.assertEqual(CACHE.prune_candidates(entries, "refs/heads/main", {"upload-did-not-complete"}, set()), {})

    def test_closed_pr_cleanup_is_scoped_and_legacy_generations_are_bounded(self):
        entries = [self.entry(1), self.entry(2), self.entry(3)]
        entries[0]["key"] = "linux-v2-arm64-sccache-0.20.0-legacy"
        entries += [self.entry(4, ref="refs/pull/10/merge"), self.entry(5, ref="refs/pull/11/merge")]
        entries += [dict(self.entry(6, ref="refs/pull/10/merge"), key="macos-arm64-unrelated")]
        closed = {"refs/pull/10/merge", "refs/heads/main"}
        plan = CACHE.prune_candidates(entries, "refs/heads/main", {entries[2]["key"]}, closed)
        self.assertEqual(plan, {4: "closed pull request", 1: "generation limit"})
        with self.assertRaises(ValueError):
            CACHE.prune_candidates(entries, "refs/heads/main", set(), set(), keep=1)

    def test_many_commits_retain_two_generations_per_family(self):
        entries = []
        for number in range(1, 31):
            current = self.entry(number)
            entries.append(current)
            remove = CACHE.prune_candidates(entries, "refs/heads/main", {current["key"]}, set())
            entries = [e for e in entries if e["id"] not in remove]
            self.assertLessEqual(len(entries), 2)
            self.assertIn(current, entries)

    def test_read_only_maintenance_does_not_delete_or_query_pull_requests(self):
        entries = [self.entry(i, ref="refs/pull/1/merge") for i in range(1, 6)]
        class ReadOnly:
            def caches(self):
                return entries
            def request(self, *args, **kwargs):
                raise AssertionError("read-only maintenance requested extra permissions")
        result = CACHE.maintain(ReadOnly(), "refs/pull/1/merge", {entries[-1]["key"]}, False)
        self.assertEqual(result["before"], result["after"])
        self.assertEqual(result["deleted"], [])

    def test_failed_upload_preserves_fallbacks_and_concurrent_deletion_is_safe(self):
        entries = [self.entry(i) for i in range(1, 4)]
        class Racing:
            def __init__(self):
                self.calls = []
            def caches(self):
                return entries
            def request(self, path, method="GET"):
                self.calls.append((path, method))
                raise urllib.error.HTTPError(path, 404, "already removed", None, None)
        api = Racing()
        CACHE.maintain(api, "refs/heads/main", {"not uploaded"}, True)
        self.assertEqual(api.calls, [])
        result = CACHE.maintain(api, "refs/heads/main", {entries[-1]["key"]}, True)
        self.assertEqual(result["deleted"], [{"id": 1, "reason": "generation limit"}])

    def test_cache_inventory_pagination_and_duplicates(self):
        api = CACHE.GitHub("owner/repository")
        with patch.object(api, "request", side_effect=[
            {"actions_caches": [self.entry(i) for i in range(100)]},
            {"actions_caches": [self.entry(99), self.entry(100)]},
        ]) as requests:
            self.assertEqual(len(api.caches()), 101)
            self.assertEqual(requests.call_count, 2)

    def test_partial_cleanup_failure_keeps_inventory_and_completed_deletions(self):
        entries = [self.entry(i) for i in range(1, 5)]
        events = []
        class PartlyAvailable:
            def caches(self):
                return entries
            def request(self, path, method="GET"):
                if path.endswith("/1"):
                    raise urllib.error.URLError("connection lost after first deletion")
        with self.assertRaises(urllib.error.URLError):
            CACHE.maintain(PartlyAvailable(), "refs/heads/main", {entries[-1]["key"]}, True, events.append)
        self.assertEqual(events[0]["before"]["entries"], entries)
        self.assertEqual(events[1], {"deleted": {"id": 2, "reason": "generation limit"}})

    def test_inventory_failures_are_observations_and_do_not_fail_verification(self):
        with tempfile.TemporaryDirectory() as directory:
            metrics = Path(directory) / "metrics"
            args = ["ci-cache.py", "maintain", "--ref", "refs/heads/main", "--protected", "a", "b", "--metrics", str(metrics)]
            for destination in ["directory", "unwritable-file"]:
                if destination == "unwritable-file":
                    shutil.rmtree(metrics)
                    metrics.write_text("cannot create a directory here")
                with patch.dict(os.environ, GITHUB_REPOSITORY="owner/repository"), patch("sys.argv", args), patch.object(CACHE.GitHub, "caches", side_effect=urllib.error.URLError("offline")), contextlib.redirect_stderr(io.StringIO()):
                    CACHE.main()
                if destination == "directory":
                    self.assertIn("error", json.loads((metrics / "cache-inventory.json").read_text()))

    def test_summary_distinguishes_archive_match_from_compiler_hits(self):
        self.assertEqual(CACHE.restore_result("new", ""), "cold")
        self.assertEqual(CACHE.restore_result("new", "old"), "prefix")
        self.assertEqual(CACHE.restore_result("new", "new"), "exact")
        with tempfile.TemporaryDirectory() as directory:
            metrics = Path(directory)
            (metrics / "sccache.txt").write_text("Cache hits       258\nCache hits (Rust) 210\nCache misses 12\n")
            (metrics / "phases.tsv").write_text("probe\t9\t0\n")
            output = io.StringIO()
            with patch.dict(os.environ, RUST_KEY="new", RUST_MATCH="old"), contextlib.redirect_stdout(output):
                CACHE.summary(metrics)
            self.assertIn("**prefix**", output.getvalue())
            self.assertIn("sccache hits: 258; misses: 12", output.getvalue())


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
