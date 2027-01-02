#!/usr/bin/env python3
"""Exercise CI failure paths without compiling Rust or starting sccache."""

import os
import contextlib
import hashlib
import http.client
import importlib.util
import io
import json
import re
import random
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest.mock import Mock, patch
import urllib.error


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("ci_cache", ROOT / "scripts/ci-cache.py")
CACHE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CACHE)


def save_base(key, *, old_ids=(), matched=""):
    return {"key": key, "old_ids": list(old_ids), "matched": matched}


class CachePolicyTest(unittest.TestCase):
    def test_compatible_changes_keep_restore_prefix_but_publish_new_results(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ["Cargo.toml", "rust-toolchain.toml", "compose.yaml"]:
                shutil.copyfile(ROOT / name, root / name)
            shutil.copytree(ROOT / "scripts", root / "scripts", dirs_exist_ok=True)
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

    def test_publication_generation_hashes_git_tree_and_bounded_epoch(self):
        # Use a real repository and the actual CLI entry point. Tests run
        # inside the Linux test container, which has no checkout .git.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("Cargo.toml", "rust-toolchain.toml", "compose.yaml"):
                shutil.copyfile(ROOT / name, root / name)
            shutil.copytree(ROOT / "scripts", root / "scripts")
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, stderr=subprocess.STDOUT)
            git("init", "-q")
            git("config", "user.name", "Cache fixture")
            git("config", "user.email", "fixture@example.invalid")
            git("config", "core.autocrlf", "false")
            git("config", "commit.gpgsign", "false")
            def write(name, content):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8")
            def commit():
                git("add", "-A")
                git("commit", "-qm", "fixture")
                return git("rev-parse", "HEAD").decode().strip()
            write("tests/ci-scripts.py", "mock-only fixture")
            write("crates/example/src/lib.rs", "fn old() {}")
            base = commit()
            first = CACHE.publication_generation(root, base, now=0)
            def cli(commit_id):
                # Freeze the clock to avoid crossing an epoch boundary during
                # the two invocations; exercise the same parser and key path.
                with patch("sys.argv",
                           ["ci-cache.py", "keys", "--root", str(root), "--arch", "arm64",
                            "--image", "test", "--commit", commit_id]), \
                     patch.object(CACHE.time, "time", return_value=0), \
                     contextlib.redirect_stdout(io.StringIO()) as output:
                    CACHE.main()
                return output.getvalue()
            original = cli(base)
            for name in ("tests/ci-scripts.py", "tests/stdlib-runner-test.py",
                         "tests/thread-integration.py", "docs/XBN-LANGUAGE-SPEC.md"):
                write(name, "changed test-only or prose fixture")
            mocks = commit()
            self.assertNotEqual(base, mocks)
            self.assertEqual(first, CACHE.publication_generation(root, mocks, now=0))
            self.assertEqual(original, cli(mocks))
            with self.assertRaisesRegex(ValueError, "differs from checkout HEAD"):
                CACHE.publication_generation(root, base, now=0)
            self.assertEqual(first, CACHE.publication_generation(root, mocks, now=CACHE.REFRESH_SECONDS-1))
            self.assertNotEqual(first, CACHE.publication_generation(root, mocks, now=CACHE.REFRESH_SECONDS))
            # Every unknown, compilation and generated input is included.
            for name in ("Cargo.lock", "tests/fixtures/fuzz/literals.xbn",
                         "docs/XBN-THREAD-SAFETY-REFERENCE.md", "crates/xbn/build.rs",
                         "tools/xbn-sdk/publisher/src/lib.rs", "tests/library-sdk.py",
                         ".github/workflows/ci.yml", "scripts/build-local.py",
                         "tests/standalone-cache-test.py", "tests/smoke.sh",
                         "tests/unknown-new-runner.py", "docs/unknown-new-doc.md"):
                before = CACHE.publication_generation(root, git("rev-parse", "HEAD").decode().strip(), now=0)
                path = root / name
                if path.exists():
                    path.write_bytes(path.read_bytes() + b"\n# cache probe\n")
                else:
                    write(name, "new file")
                current = commit()
                self.assertNotEqual(before, CACHE.publication_generation(root, current, now=0), name)
            before = CACHE.publication_generation(root, current, now=0)
            (root / "crates/example/src/lib.rs").unlink()
            current = commit()
            self.assertNotEqual(before, CACHE.publication_generation(root, current, now=0))
            saved = (root / "Cargo.lock").read_bytes()
            write("Cargo.lock", "dirty")
            with self.assertRaises(subprocess.CalledProcessError):
                CACHE.publication_generation(root, current, now=0)
            # A staged modification followed by a worktree restoration must
            # not evade the independent index check.
            git("add", "Cargo.lock")
            (root / "Cargo.lock").write_bytes(saved)
            git("diff", "--quiet", current, "--")
            with self.assertRaises(subprocess.CalledProcessError):
                CACHE.publication_generation(root, current, now=0)
            git("reset", "-q", "HEAD", "--", "Cargo.lock")
            CACHE.publication_generation(root, current, now=0)

    def test_excluded_sources_are_not_directly_embedded_by_rust(self):
        for directory in (ROOT / "crates", ROOT / "tools/xbn-sdk"):
            for path in directory.rglob("*.rs"):
                for included in re.findall(r'include(?:_str|_bytes)!\s*\(\s*"([^"]+)"',
                                           path.read_text(encoding="utf-8")):
                    file = (path.parent / included).resolve()
                    if file.is_relative_to(ROOT):
                        self.assertNotIn(file.relative_to(ROOT).as_posix().encode(), CACHE.NON_BUILD_INPUTS)
        self.assertNotIn(b"docs/XBN-THREAD-SAFETY-REFERENCE.md", CACHE.NON_BUILD_INPUTS)

    def test_exact_archive_hits_do_not_gate_verification(self):
        for workflow in ("ci", "macos", "windows"):
            steps = re.split(r"(?m)^      - ", (ROOT / f".github/workflows/{workflow}.yml").read_text())[1:]
            for step in steps:
                if step.startswith("name: Save cache") or "ci-cache.py maintain" in step:
                    continue
                self.assertNotRegex(step, r"(?m)^        if:[^\n]*(cache-hit|cache-matched-key)")
            if workflow == "ci":
                self.assertTrue(any("docker compose run" in step and "Run Linux verification" in step for step in steps))
            else:
                self.assertTrue(any("cargo test --workspace" in step for step in steps))
                self.assertTrue(any("Local standalone verification" in step for step in steps))

    @staticmethod
    def entry(number, ref="refs/heads/main", arch="arm64", kind="rust"):
        prefix = f"linux-v3-{arch}-sccache-0.20.0-" if kind == "rust" else f"linux-smoke-v2-{arch}-release-track-allocations-"
        return {"id": number, "ref": ref, "key": prefix + "a" * 24 + f"-{number:040x}",
                "version": "tar-zstd-A",
                "created_at": f"2026-11-28T12:00:{number:02d}Z", "size_in_bytes": 100}

    def test_rotation_rejects_incomplete_restored_archives(self):
        old = self.entry(1)
        keys = {"rust": self.entry(2)["key"]}
        matched = {"rust": old["key"]}
        self.assertEqual(CACHE.restored_victim(CACHE.MAIN, keys, matched, [old], "rust"), old)
        for field, values in (("version", [None, "", " ", True]),
                              ("size_in_bytes", [None, 0, -1, True, 1.0, "100"])):
            for value in values:
                with self.subTest(field=field, value=value):
                    self.assertIsNone(CACHE.restored_victim(
                        CACHE.MAIN, keys, matched, [dict(old, **{field: value})], "rust"))
        self.assertIsNone(CACHE.restored_victim(CACHE.MAIN, keys, matched,
                                                [old, dict(old, id=3)], "rust"))

    def test_pruning_keeps_published_snapshot_and_newest_fallback(self):
        entries = [self.entry(i) for i in range(1, 6)]
        entries += [self.entry(6, arch="amd64"), self.entry(7, kind="smoke"),
                    self.entry(8, ref="refs/pull/10/merge")]
        protected = [save_base(entries[2]["key"])]  # A slower job may publish after a newer one.
        self.assertEqual(set(CACHE.prune_candidates(entries, "refs/heads/main", protected, set())), {1, 2, 4})
        self.assertEqual(CACHE.prune_candidates(entries, "refs/heads/main", [save_base("upload-did-not-complete")], set()), {})

    def test_closed_pr_cleanup_is_scoped_and_legacy_generations_are_bounded(self):
        entries = [self.entry(1), self.entry(2), self.entry(3)]
        entries[0]["key"] = "linux-v2-arm64-sccache-0.20.0-" + ("c"*64 + "-")*2 + "1"*40
        entries += [self.entry(4, ref="refs/pull/10/merge"), self.entry(5, ref="refs/pull/11/merge")]
        entries += [dict(self.entry(6, ref="refs/pull/10/merge"), key="macos-arm64-unrelated")]
        closed = {"refs/pull/10/merge", "refs/heads/main"}
        plan = CACHE.prune_candidates(entries, "refs/heads/main", [save_base(entries[2]["key"])], closed)
        self.assertEqual(plan, {4: "closed pull request", 1: "generation limit"})
        with self.assertRaises(ValueError):
            CACHE.prune_candidates(entries, "refs/heads/main", set(), set(), keep=1)

    def test_cleanup_requires_a_new_id_and_preserves_working_restore_and_other_versions(self):
        entries = [self.entry(i) for i in range(1, 7)]
        primary, matched = entries[3]["key"], entries[0]["key"]
        for e in entries[2:4]:
            e["version"] = "tar-zstd-B"
        basis = save_base(primary, old_ids=[4], matched=matched)
        def prune(bases):
            return CACHE.prune_candidates(entries, CACHE.MAIN, bases, set())
        self.assertEqual(prune([]), {})       # Save was skipped.
        self.assertEqual(prune([basis]), {})  # Cache action warned/no new version.
        entries.append(dict(entries[3], id=7, version="tar-zstd-A"))
        self.assertEqual(set(prune([basis])), {2, 5})
        del entries[-1]["version"]
        self.assertEqual(prune([basis]), {})  # REST did not supply a storage version.
        entries[-1]["version"] = "tar-zstd-A"
        # An ambiguous observation gives no evidence of which ID this job saved.
        entries.append(dict(entries[3], id=8, version="tar-zstd-C"))
        self.assertEqual(prune([basis]), {})

    def test_only_full_keys_from_known_generators_are_managed(self):
        h, commit = "f"*64, "e"*40
        valid = [f"linux-v2-arm64-sccache-0.20.0-{h}-{h}-{commit}",
                 f"linux-smoke-v1-amd64-release-track-allocations-{h}-{h}-{commit}",
                 f"linux-amd64-sccache-0.20.0-{h}-{h}",
                 f"linux-v3-amd64-sccache-0.20.0-{h[:24]}-{commit}",
                 f"macos-smoke-v1-arm64-release-track-allocations-{h[:24]}-{commit}",
                 f"windows-standalone-v1-x86_64-{h[:24]}-{commit}"]
        for key in valid:
            self.assertIsNotNone(CACHE.family(key), key)
            for bad in (key[:-1], key+"2", key+"-extra", key+"\n"):
                self.assertIsNone(CACHE.family(bad), bad)
        unknown = ["linux-standalone-v1-arm64-custom-tools",
                   f"macos-rust-v1-x86_64-release-track-allocations-{h[:24]}-{commit}",
                   f"linux-standalone-v1-x86_64-{h[:24]}-{commit}"]
        entries = [dict(self.entry(i), key=k, ref="refs/pull/42/merge") for i, k in enumerate(unknown)]
        self.assertEqual(CACHE.prune_candidates(entries, CACHE.MAIN, [], {"refs/pull/42/merge"}), {})

    def test_many_commits_retain_two_generations_per_family(self):
        entries = []
        for number in range(1, 31):
            current = self.entry(number)
            entries.append(current)
            remove = CACHE.prune_candidates(entries, "refs/heads/main", [save_base(current["key"])], set())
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
        result = CACHE.maintain(api, CACHE.MAIN, {entries[-1]["key"]}, True,
                                save_bases=[save_base(entries[-1]["key"])])
        self.assertEqual(result["deleted"], [{"id": 1, "reason": "generation limit"}])

    def test_concurrent_deletion_through_http_request(self):
        kept = [self.entry(1), self.entry(2)]
        entries = kept + [self.entry(3, ref="refs/pull/10/merge", arch="amd64"),
                          self.entry(4, ref="refs/pull/10/merge")]
        api = CACHE.GitHub("owner/repository")
        api.base = "https://api.example.invalid"
        missing = urllib.error.HTTPError("actions/caches/4", 404, "Not Found", None, io.BytesIO())
        self.addCleanup(missing.close)
        with patch.object(CACHE.urllib.request, "urlopen", side_effect=[
            io.BytesIO(json.dumps({"total_count": len(entries), "actions_caches": entries}).encode()),
            io.BytesIO(b'{"state": "closed"}'),
            missing,
            io.BytesIO(json.dumps({"total_count": 3, "actions_caches": kept + [entries[2]]}).encode()),
        ]) as requests:
            result = CACHE.maintain(api, "refs/heads/main", {kept[-1]["key"]}, True)
        self.assertEqual(result["after"]["entries"], kept)
        self.assertEqual([entry["id"] for entry in result["deleted"]], [4])
        self.assertEqual(
            [(call.args[0].get_method(), call.args[0].selector.split("?")[0])
             for call in requests.call_args_list],
            [("GET", "/repos/owner/repository/actions/caches"),
             ("GET", "/repos/owner/repository/pulls/10"),
             ("DELETE", "/repos/owner/repository/actions/caches/4"),
             ("GET", "/repos/owner/repository/actions/caches")])

    def test_http_maintenance_failures_remain_visible_without_failing_verification(self):
        entries = [self.entry(i) for i in range(1, 5)]
        for method, path, error in [
            ("GET", "actions/caches", urllib.error.HTTPError("actions/caches", 404, "Not Found", None, io.BytesIO())),
            ("GET", "pulls/10", urllib.error.HTTPError("pulls/10", 404, "Not Found", None, io.BytesIO())),
            ("DELETE", "actions/caches/2", urllib.error.HTTPError("actions/caches/2", 401, "Unauthorized", None, io.BytesIO())),
            ("DELETE", "actions/caches/2", urllib.error.HTTPError("actions/caches/2", 403, "Forbidden", None, io.BytesIO())),
            ("DELETE", "actions/caches/2", urllib.error.HTTPError("actions/caches/2", 429, "Too Many Requests", None, io.BytesIO())),
            ("DELETE", "actions/caches/2", urllib.error.HTTPError("actions/caches/2", 503, "Service Unavailable", None, io.BytesIO())),
            ("DELETE", "actions/caches/2", TimeoutError("timed out")),
        ]:
            if isinstance(error, urllib.error.HTTPError):
                self.addCleanup(error.close)
            with self.subTest(method=method, error=error), tempfile.TemporaryDirectory() as directory:
                metrics = Path(directory)
                args = ["ci-cache.py", "maintain", "--ref", "refs/heads/main",
                        "--protected", entries[-1]["key"], "--write", "--metrics", str(metrics)]
                inventory = entries + [self.entry(5, ref="refs/pull/10/merge")] if path == "pulls/10" else entries
                responses = [] if path == "actions/caches" else [
                    io.BytesIO(json.dumps({"total_count": len(inventory), "actions_caches": inventory}).encode())]
                responses.append(error)
                error_text = str(error)
                warning = io.StringIO()
                with patch.dict(os.environ, GITHUB_REPOSITORY="owner/repository",
                                RUST_SAVE_BASE=json.dumps(save_base(entries[-1]["key"])), GITHUB_API_URL="https://api.example.invalid"), \
                        patch("sys.argv", args), \
                        patch.object(CACHE.urllib.request, "urlopen", side_effect=responses) as requests, \
                        contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(warning):
                    self.assertIsNone(CACHE.main())
                self.assertEqual(requests.call_count, len(responses))
                request = requests.call_args.args[0]
                self.assertEqual(request.get_method(), method)
                self.assertEqual(request.selector.split("?")[0], f"/repos/owner/repository/{path}")
                self.assertEqual(str(error), error_text)
                message = f"{method} {path}: {error_text}"
                self.assertIn(f"::warning::Cache maintenance unavailable: {message}", warning.getvalue())
                self.assertEqual(json.loads((metrics / "cache-inventory.json").read_text()), {"error": message})

    def test_incomplete_inventory_response_warns_without_deleting(self):
        wire = io.BytesIO(b"HTTP/1.1 200 OK\r\nContent-Length: 42\r\n\r\n{}")
        response = http.client.HTTPResponse(Mock(makefile=Mock(return_value=wire)))
        response.begin()
        with tempfile.TemporaryDirectory() as directory:
            metrics = Path(directory)
            args = ["ci-cache.py", "maintain", "--ref", "refs/heads/main", "--protected",
                    self.entry(1)["key"], "--write", "--metrics", str(metrics)]
            warning = io.StringIO()
            with patch.dict(os.environ, GITHUB_REPOSITORY="owner/repository"), \
                    patch("sys.argv", args), \
                    patch.object(CACHE.urllib.request, "urlopen", return_value=response) as requests, \
                    contextlib.redirect_stderr(warning):
                self.assertIsNone(CACHE.main())
            requests.assert_called_once()
            self.assertEqual(requests.call_args.args[0].get_method(), "GET")
            message = f"GET actions/caches: {http.client.IncompleteRead(b'{}', 40)}"
            self.assertIn(f"::warning::Cache maintenance unavailable: {message}", warning.getvalue())
            self.assertEqual(json.loads((metrics / "cache-inventory.json").read_text()), {"error": message})

    def test_cache_inventory_pagination_and_duplicates(self):
        api = CACHE.GitHub("owner/repository")
        with patch.object(api, "request", side_effect=[
            {"total_count": 101, "actions_caches": [self.entry(i) for i in range(100)]},
            {"total_count": 101, "actions_caches": [self.entry(99), self.entry(100)]},
        ]) as requests:
            self.assertEqual(len(api.caches()), 101)
            self.assertEqual(requests.call_count, 2)

    def test_incomplete_post_save_listing_fails_closed(self):
        api = CACHE.GitHub("owner/repository")
        current = self.entry(3)
        with patch.object(api, "request", return_value={"total_count": 4, "actions_caches":
                [self.entry(1), self.entry(2), current]}) as requests, self.assertRaises(ValueError):
            CACHE.maintain(api, CACHE.MAIN, {current["key"]}, True, save_bases=[save_base(current["key"])])
        requests.assert_called_once()
        self.assertEqual(requests.call_args.args, ("actions/caches",))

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
            CACHE.maintain(PartlyAvailable(), CACHE.MAIN, {entries[-1]["key"]}, True, events.append,
                           save_bases=[save_base(entries[-1]["key"])])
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


class CacheAdmissionTest(unittest.TestCase):
    TARGETS = tuple(CACHE.BUDGET)
    SIZES = [(408, 148, 375), (290, 315, 392), (566, 152, 372), (560, 199, 282)]
    MB = 10**6

    def setUp(self):
        self.entries = []
        self.sequence = 0
        self.deleted = []
        self.main_head = f"{2:040x}"
        self.api = Mock()
        self.api.caches.side_effect = lambda **kw: list(self.entries)
        def request(path, method="GET"):
            if path == "git/ref/heads/main":
                self.assertEqual(method, "GET")
                return {"ref": CACHE.MAIN, "object": {"type": "commit", "sha": self.main_head}}
            if path.startswith("pulls/"):
                return {"state": "closed" if path.endswith("123") else "open"}
            if path.startswith("branches/"):
                if path.endswith("deleted"):
                    raise urllib.error.HTTPError(path, 404, "", None, None)
                return {}
            self.assertEqual(method, "DELETE")
            i = int(path.rsplit("/", 1)[-1])
            self.deleted.append(i)
            self.entries[:] = [e for e in self.entries if e["id"] != i]
        self.api.request.side_effect = request

    def keys(self, target, version, recipe="default"):
        os_name, arch = target
        a = f"linux-v3-{arch}-sccache-0.20.0" if os_name == "linux" else f"{os_name}-rust-v1-{arch}-release-track-allocations"
        b = f"linux-smoke-v2-{arch}-release-track-allocations" if os_name == "linux" else f"{os_name}-smoke-v1-{arch}-release-track-allocations"
        digest = hashlib.sha256(recipe.encode()).hexdigest()[:24]
        return {k: f"{p}-{digest}-{version:040x}" for k, p in
                zip(CACHE.KINDS, [a, b, f"{os_name}-standalone-v1-{arch}"])}

    def put(self, key, size, ref=CACHE.MAIN):
        self.sequence += 1
        self.entries.append({"key": key, "size_in_bytes": size, "id": self.sequence,
                             "created_at": f"{self.sequence:05d}", "version": "tar-zstd-A", "ref": ref})
        return self.sequence

    def sizes(self, target):
        return dict(zip(CACHE.KINDS, (n*self.MB for n in self.SIZES[self.TARGETS.index(target)])))

    def seed(self, target, version, ref=CACHE.MAIN, recipe="default"):
        keys = self.keys(target, version, recipe)
        return [self.put(keys[k], n, ref) for k, n in self.sizes(target).items()]

    def plan(self, target, version, ref=CACHE.MAIN, sizes=None, matched=None, keys=None):
        sizes = self.sizes(target) if sizes is None else sizes
        return list(CACHE.admission(self.api, ref, keys or self.keys(target, version), sizes,
                                    matched or {}, lambda _: None))

    def test_four_parallel_writers_and_repeated_linux_preserve_every_main_cache(self):
        # Every writer can see the *same* pre-upload repository inventory.
        for target in self.TARGETS:
            self.seed(target, 1)
        self.put("unmanaged", 650*self.MB)
        for target in self.TARGETS:
            self.assertEqual(set(self.plan(target, 2)), set(CACHE.KINDS))
        for target in self.TARGETS:
            self.seed(target, 2)
        for version in range(3, 20):
            before = {e["id"] for e in self.entries if e["key"].startswith(("macos-", "windows-"))}
            for target in self.TARGETS[:2]:
                self.assertEqual(set(self.plan(target, version)), set(CACHE.KINDS))
                self.seed(target, version)
            self.assertTrue(before.issubset(e["id"] for e in self.entries))
            self.assertLess(sum(e["size_in_bytes"] for e in self.entries), 10*CACHE.GB)

    def test_missing_or_failed_upload_never_removes_the_last_compatible_main_snapshot(self):
        target = self.TARGETS[0]
        keep = self.seed(target, 1)
        keep += self.seed(target, 2, recipe="other")
        self.put("unknown", 1100*self.MB)
        self.plan(target, 3)
        self.assertTrue(set(keep).isdisjoint(self.deleted))
        self.assertEqual(self.plan(target, 4, sizes={"rust": 11*CACHE.GB}), [])
        self.assertTrue(set(keep).isdisjoint(self.deleted))

    def test_preflight_preserves_compatible_versions_and_leaves_foreign_keys_unmanaged(self):
        target = self.TARGETS[0]
        rust = self.keys(target, 1)["rust"]
        ids = {self.put(rust, 700*self.MB)}
        ids.add(self.put(self.keys(target, 2)["rust"], 700*self.MB))
        self.entries[-1]["version"] = "tar-zstd-B"
        ids.add(self.put("linux-standalone-v1-arm64-custom-tools", 650*self.MB, "refs/pull/123/merge"))
        self.assertEqual(self.plan(target, 3, sizes={"rust": 900*self.MB}), [])
        self.assertTrue(ids.isdisjoint(self.deleted))

    def test_admission_records_only_current_ref_ids_and_actual_matched_key(self):
        target = self.TARGETS[0]
        keys = self.keys(target, 3)
        matched = {"rust": self.keys(target, 1)["rust"]}
        self.put(keys["rust"], self.MB, "refs/heads/other")
        old = self.put(keys["rust"], self.MB)
        self.entries[-1]["version"] = "tar-zstd-B"
        got = CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": self.MB}, matched, lambda _: None)
        self.assertEqual(got, {"rust": save_base(keys["rust"], old_ids=[old], matched=matched["rust"])})

    def test_unmanaged_entries_and_overspent_other_targets_count(self):
        target = self.TARGETS[0]
        keep = self.seed(target, 1)
        self.put(self.keys(self.TARGETS[2], 1)["rust"], 5*CACHE.GB)
        self.assertEqual(self.plan(target, 2), [])
        self.assertTrue(set(keep).isdisjoint(self.deleted))
        self.assertFalse(self.deleted)

    def test_pressure_prefers_closed_pull_and_deleted_branch_to_open_pull(self):
        target = self.TARGETS[0]
        keep = self.seed(target, 1)
        self.put("unknown", 800*self.MB)
        key = self.keys(target, 8)["rust"]
        open_pull = self.put(key, 300*self.MB, "refs/pull/10/merge")
        old = {self.put(key, 600*self.MB, ref)
               for ref in ("refs/pull/123/merge", "refs/heads/deleted")}
        self.plan(target, 9, sizes={"rust": 400*self.MB})
        self.assertEqual(set(self.deleted), old)
        self.assertNotIn(open_pull, self.deleted)
        self.assertTrue(set(keep).isdisjoint(self.deleted))

    def test_branch_cannot_take_main_seed_or_evict_main_under_pressure(self):
        target = self.TARGETS[2]
        self.assertEqual(self.plan(target, 2, "refs/heads/test", sizes={"rust": 1300*self.MB}), [])
        for version in [1, 2]:
            self.seed(target, version)
        self.assertEqual(self.plan(target, 3, "refs/heads/test", sizes={"rust": 600*self.MB}), [])
        self.assertFalse(self.deleted)

    def test_disabled_standalone_is_charged_but_never_deleted(self):
        target = self.TARGETS[0]
        keys = self.keys(target, 1)
        del keys["standalone"]
        self.put(self.keys(target, 2)["standalone"], 2100*self.MB, "refs/heads/deleted")
        self.assertEqual(self.plan(target, 1, sizes={"smoke": 100*self.MB}, keys=keys), [])
        self.assertFalse(self.deleted)

    def test_404_delete_race_is_safe_but_forbidden_or_incomplete_api_fails_closed(self):
        target = self.TARGETS[0]
        self.seed(target, 1)
        self.seed(target, 2)
        request = self.api.request.side_effect
        for status in [403, 404]:
            def racing(path, method="GET"):
                if method == "DELETE":
                    if status == 404:
                        request(path, method)  # another writer wins
                    raise urllib.error.HTTPError(path, status, "", None, None)
                return request(path, method)
            self.api.request.side_effect = racing
            if status == 403:
                with self.assertRaises(urllib.error.HTTPError):
                    self.plan(target, 3)
            else:
                self.assertEqual(set(self.plan(target, 3)), set(CACHE.KINDS))
        real = CACHE.GitHub("owner/repo")
        with patch.object(real, "request", return_value={"total_count": 2, "actions_caches": []}):
            with self.assertRaises(ValueError):
                real.caches(repository_wide=True)

    def test_probe_failure_writes_no_admission_and_exact_hits_skip_probe(self):
        target = self.TARGETS[0]
        env = {"GITHUB_REPOSITORY": "owner/repo", "GITHUB_REF": CACHE.MAIN,
               "STANDALONE_CACHE_ENABLED": "false"}
        self.main_head = f"{10:040x}"
        env["GITHUB_SHA"] = self.main_head
        for k, v in self.keys(target, 10).items():
            env.update({k.upper()+"_KEY": v, k.upper()+"_MATCH": v, k.upper()+"_PATHS": "folder"})
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp)/"output"
            env["GITHUB_OUTPUT"] = str(output)
            with patch.dict(os.environ, env), patch.object(CACHE, "upload_bytes") as probe:
                self.assertEqual(CACHE.prepare_save(self.api, Path(temp)/"state"), {})
                probe.assert_not_called()
                self.api.caches.assert_not_called()
                os.environ["RUST_MATCH"] = ""
                probe.side_effect = ValueError("unable to measure")
                with patch("sys.argv", ["ci-cache.py", "prepare-save", "--state", str(Path(temp)/"state")]), \
                     patch.object(CACHE, "GitHub", return_value=self.api), contextlib.redirect_stderr(io.StringIO()):
                    self.assertIsNone(CACHE.main())
                probe.assert_called_once()
                self.assertEqual(self.api.caches.call_count, 2)
                self.api.request.assert_called_once_with("git/ref/heads/main")
                self.assertFalse(output.exists())

    def slot_env(self, keys, matched, ref=CACHE.MAIN):
        self.main_head = keys["rust"].rsplit("-", 1)[-1]
        env = {"GITHUB_REF": ref, "GITHUB_SHA": self.main_head,
               "STANDALONE_CACHE_ENABLED": str("standalone" in keys).lower()}
        for k, key in keys.items():
            env.update({k.upper()+"_KEY": key, k.upper()+"_MATCH": matched.get(k, ""),
                        k.upper()+"_PATHS": k})
        return env

    def test_mixed_publication_generations_are_rejected(self):
        keys = self.keys(("windows", "x86_64"), 2)
        keys["smoke"] = self.keys(("windows", "x86_64"), 3)["smoke"]
        with self.assertRaisesRegex(ValueError, "mixed cache publication generations"):
            CACHE.cache_space(self.api, CACHE.MAIN, keys, {})
        self.api.caches.assert_not_called()

    def test_content_key_and_current_main_commit_are_independent(self):
        target = ("windows", "x86_64")
        keys = self.keys(target, 9)
        env = self.slot_env(keys, keys)
        current = f"{2:040x}"
        self.main_head = current
        env["GITHUB_SHA"] = current
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, env), \
             patch.object(CACHE, "upload_bytes", return_value=100*self.MB) as probe:
            state = Path(directory)/"state"
            # Exact hit: no probe, even though the generation differs from HEAD.
            self.assertEqual(CACHE.prepare_save(self.api, state), {})
            probe.assert_not_called()
            # The same immutable key may have expired; a cold restore saves it.
            os.environ["RUST_MATCH"] = ""
            self.assertEqual(set(CACHE.prepare_save(self.api, state)), {"rust"})
            probe.assert_called_once()
            self.put(keys["rust"], 100*self.MB)
            self.assertEqual(CACHE.prepare_save(self.api, state), {})
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, env), \
             patch.object(CACHE, "upload_bytes") as probe:
            os.environ["GITHUB_SHA"] = "bad"
            with self.assertRaisesRegex(ValueError, "invalid current commit"):
                CACHE.prepare_save(self.api, Path(directory)/"state")
            os.environ["GITHUB_SHA"] = f"{1:040x}"
            os.environ["RUST_MATCH"] = ""
            with self.assertRaisesRegex(ValueError, "not current main"):
                CACHE.prepare_save(self.api, Path(directory)/"state")
            probe.assert_not_called()

    def test_main_rotation_reproduces_all_four_stalled_targets(self):
        # Latest main log inventories (after the preceding successful saves).
        # Rust was skipped at the listed preflight limits although its old
        # archive alone was larger. Measurements below are conservative
        # complete archive sizes for this simulated next generation.
        observed = {
            ("windows", "x86_64"): (883673889, 386957409, 358652114, 720716588),
            ("macos", "arm64"): (894951474, 196259899, 568648877, 740139750),
            ("linux", "amd64"): (743388217, 365811414, 390830355, 749970014),
            ("linux", "arm64"): (731741419, 192863415, 438098022, 787297144),
        }
        for target, (rust, smoke, standalone, stalled) in observed.items():
            with self.subTest(target=target), tempfile.TemporaryDirectory() as temp:
                self.entries.clear()
                self.deleted.clear()
                old, keys = self.keys(target, 1), self.keys(target, 2)
                # Main's restored snapshots at preflight; older generations
                # may be retired, so they do not change its measured limit.
                old_ids = {k: self.put(old[k], v) for k, v in
                           (("rust", rust), ("standalone", standalone), ("smoke", smoke))}
                self.assertEqual(CACHE.measurement_limit(self.api, CACHE.MAIN, keys, old), stalled)
                measured = {"rust": max(stalled + 1, int(rust*1.1)),
                            "smoke": int(smoke*1.1), "standalone": int(standalone*1.1)}
                self.assertLessEqual(sum(measured.values()), CACHE.BUDGET[target])
                env = self.slot_env(keys, old)
                def probe(kind, limit):
                    return measured[kind] if measured[kind] <= limit else None
                with patch.dict(os.environ, env), patch.object(CACHE, "upload_bytes", side_effect=probe):
                    state = Path(temp)/"state"
                    confirmed = set()
                    for kind in ("rust", "standalone", "smoke"):
                        prior = set(self.deleted)
                        result = CACHE.prepare_save(self.api, state)
                        self.assertEqual(set(result), {kind})
                        # A previously replaced family's old archive may be
                        # removed as an ordinary fallback, but not a next one.
                        self.assertTrue(set(self.deleted)-prior <= {old_ids[kind]} | confirmed)
                        self.put(keys[kind], measured[kind])
                        confirmed.add(old_ids[kind])
                    self.assertEqual(CACHE.prepare_save(self.api, state), {})
                    self.assertEqual(set(json.loads(state.read_text())["saved"]), set(CACHE.KINDS))
                self.assertIn(old_ids["rust"], self.deleted)
                self.assertLessEqual(sum(e["size_in_bytes"] for e in self.entries), CACHE.BUDGET[target])

    def test_rotation_requires_completed_unique_restored_main_archive(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2)
        old_id = self.put(old["rust"], 900*self.MB)
        self.put(old["smoke"], 1300*self.MB)
        for ref, match, size in [(CACHE.MAIN, {}, 800), ("refs/heads/feature", old, 800),
                                 (CACHE.MAIN, old, 1200)]:
            self.assertEqual(CACHE.admission(self.api, ref, keys, {"rust": size*self.MB}, match,
                                             rotate=True, commit=self.main_head), {})
            self.assertFalse(self.deleted)
        self.put(old["rust"], 1*self.MB)
        self.entries[-1]["version"] = "tar-zstd-B"
        self.assertEqual(CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB}, old,
                                         rotate=True, commit=self.main_head), {})
        self.assertFalse(self.deleted)
        self.entries.pop()
        self.assertEqual(set(CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB}, old,
                                             rotate=True, commit=self.main_head)), {"rust"})
        self.assertEqual(self.deleted, [old_id])

    def test_incompatible_rotation_preserves_existing_compatible_or_ambiguous_archive(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2, recipe="new")
        for mode in ("compatible", "incomplete-compatible", "duplicate", "incomplete-old", "tie", "foreign"):
            with self.subTest(mode=mode):
                self.entries.clear()
                self.deleted.clear()
                self.put(old["rust"], 900*self.MB)
                self.put(old["smoke"], 1200*self.MB)
                if mode in ("compatible", "incomplete-compatible"):
                    self.put(keys["rust"], self.MB)
                    if mode == "incomplete-compatible":
                        self.entries[-1]["version"] = ""
                elif mode == "duplicate":
                    self.put(old["rust"], self.MB)
                elif mode == "incomplete-old":
                    self.entries[0]["version"] = ""
                elif mode == "tie":
                    self.put(self.keys(target, 3)["rust"], self.MB)
                    self.entries[-1]["created_at"] = self.entries[0]["created_at"]
                else:
                    self.entries[0]["ref"] = "refs/heads/feature"
                ref = "refs/heads/feature" if mode == "foreign" else CACHE.MAIN
                _, _, _, _, active, keep = CACHE.cache_space(self.api, ref, keys, {})
                self.assertIsNone(CACHE.incompatible_victim(ref, keys, {}, active, "rust"))
                CACHE.admission(self.api, ref, keys, {"rust": 800*self.MB}, {},
                                rotate=True, commit=self.main_head)
                # Ordinary retirement remains possible; no protected archive
                # may be selected by the cold-migration exception.
                self.assertTrue(keep.isdisjoint(self.deleted))

    def test_incompatible_rotation_only_when_required_and_stops_on_unconfirmed_save(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2, recipe="new")
        rust = self.put(old["rust"], 900*self.MB)
        self.put(old["smoke"], 1200*self.MB)
        self.assertEqual(set(CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 100*self.MB}, {},
                                             rotate=True, commit=self.main_head)), {"rust"})
        self.assertFalse(self.deleted)
        del keys["standalone"]
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, self.slot_env(keys, {})), \
             patch.object(CACHE, "upload_bytes", return_value=800*self.MB) as probe:
            state = Path(temp)/"state"
            self.assertEqual(set(CACHE.prepare_save(self.api, state)), {"rust"})
            self.assertEqual(self.deleted, [rust])
            self.assert_upload_unconfirmed(state)
            probe.assert_called_once()

    def test_incompatible_rotation_requires_complete_measurement_and_current_main(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2, recipe="new")
        del keys["standalone"]
        self.put(old["rust"], 900*self.MB)
        self.put(old["smoke"], 1200*self.MB)
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, self.slot_env(keys, {})), \
             patch.object(CACHE, "upload_bytes", return_value=None) as probe:
            self.assertEqual(CACHE.prepare_save(self.api, Path(temp)/"state"), {})
            self.assertFalse(self.deleted)
            self.assertTrue(probe.called)
        self.main_head = "f"*40
        with self.assertRaisesRegex(ValueError, "not current main"):
            CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB}, {},
                            rotate=True, commit="e"*40)
        self.assertFalse(self.deleted)

    def test_incompatible_rotation_rechecks_prefix_before_deletion(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2, recipe="new")
        self.put(old["rust"], 900*self.MB)
        self.put(old["smoke"], 1200*self.MB)
        initial = list(self.entries)
        self.put(self.keys(target, 3, recipe="new")["rust"], self.MB)
        later = list(self.entries)
        self.api.caches.side_effect = [initial, later]
        with self.assertRaisesRegex(ValueError, "retirement candidate changed"):
            CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB}, {},
                            rotate=True, commit=self.main_head)
        self.assertFalse(self.deleted)

    def test_cold_rotation_stops_when_confirmed_archive_disappears_before_deletion(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2, recipe="new")
        for capacity_grew in (False, True):
            with self.subTest(capacity_grew=capacity_grew):
                self.entries.clear()
                self.deleted.clear()
                self.put(old["rust"], 900*self.MB)
                confirmed = self.put(keys["smoke"], 1200*self.MB)
                initial = list(self.entries)
                self.entries.pop()
                if not capacity_grew:
                    # A different ID consumes the space of the lost upload.
                    self.put(keys["smoke"], 1200*self.MB)
                later = list(self.entries)
                self.api.caches.side_effect = [initial, later]
                with self.assertRaisesRegex(ValueError, "previously confirmed cache disappeared"):
                    CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB},
                                    {"smoke": keys["smoke"]}, rotate=True,
                                    commit=self.main_head, confirmed=[confirmed])
                self.assertFalse(self.deleted)

    def test_existing_primary_allows_only_non_destructive_save(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2)
        old_id = self.put(old["rust"], 750*self.MB)
        self.put(keys["rust"], 800*self.MB)
        self.put(old["smoke"], 700*self.MB)
        self.assertEqual(CACHE.measurement_limit(self.api, CACHE.MAIN, keys, {}, "rust"), 100*self.MB)
        self.assertEqual(CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB}, {},
                                         rotate=True, commit=self.main_head), {})
        self.assertFalse(self.deleted)
        # A proven full measurement fitting without deletion can still save
        # an archive with another server-side version.
        result = CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 50*self.MB}, {},
                                 rotate=True, commit=self.main_head)
        self.assertEqual(set(result), {"rust"})
        self.assertFalse(self.deleted)
        # Missing version metadata is not evidence that another upload is safe.
        self.entries[1].pop("version")
        del keys["standalone"]
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, self.slot_env(keys, {})), \
             patch.object(CACHE, "upload_bytes",
                          side_effect=lambda k, limit: (800*self.MB if k == "rust" else 50*self.MB)
                          if (800*self.MB if k == "rust" else 50*self.MB) <= limit else None) as probe:
            state = Path(temp)/"state"
            # Rust's existing primary cannot cause a deletion; other family
            # still gets admission and no protected archive is retired.
            self.assertEqual(set(CACHE.prepare_save(self.api, state)), {"smoke"})
            self.assertEqual([c.args[0] for c in probe.call_args_list], ["rust", "smoke"])
            self.assertFalse(self.deleted)
            self.assertIn(old_id, [e["id"] for e in self.entries])

    def test_primary_appears_just_before_ordinary_retirement(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2)
        self.put(old["rust"], 750*self.MB)
        self.put(self.keys(target, 3)["rust"], 800*self.MB)
        self.put(old["smoke"], 700*self.MB)
        initial = list(self.entries)
        self.put(keys["rust"], self.MB)
        self.api.caches.side_effect = [initial, list(self.entries)]
        self.assertEqual(CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB}, {},
                                         rotate=True, commit=self.main_head), {})
        self.assertFalse(self.deleted)

    def test_primary_with_no_space_skips_compression(self):
        target = ("windows", "x86_64")
        keys = self.keys(target, 2)
        self.put(keys["rust"], 800*self.MB)
        self.put(keys["smoke"], 1550*self.MB)
        del keys["standalone"]
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ,
                self.slot_env(keys, {"smoke": keys["smoke"]})), \
             patch.object(CACHE, "upload_bytes") as probe:
            self.assertEqual(CACHE.prepare_save(self.api, Path(temp)/"state"), {})
            probe.assert_not_called()
            self.assertFalse(self.deleted)

    def test_live_ordinary_retirement_checks_free_and_new_protection(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2)
        for mode in ("free", "protected", "missing", "size", "ref", "version"):
            with self.subTest(mode=mode):
                self.entries.clear()
                self.deleted.clear()
                self.put(old["rust"], 300*self.MB)
                self.put(self.keys(target, 3)["rust"], 800*self.MB)
                self.put(old["smoke"], 1000*self.MB)
                initial = [dict(e) for e in self.entries]
                if mode in ("free", "protected"):
                    self.entries.pop(1)
                    if mode == "protected":
                        self.put(old["standalone"], 800*self.MB)
                elif mode == "missing":
                    self.entries.pop(0)
                    self.put(old["standalone"], 300*self.MB)
                elif mode == "size":
                    self.entries[0]["size_in_bytes"] += self.MB
                elif mode == "ref":
                    self.entries[0]["ref"] = "refs/heads/other"
                else:
                    self.entries[0]["version"] = "another-version"
                self.api.caches.side_effect = [initial, list(self.entries)]
                if mode == "free":
                    result = CACHE.admission(self.api, CACHE.MAIN, keys, {"smoke": 500*self.MB},
                                             {"smoke": old["smoke"]}, rotate=True, commit=self.main_head)
                    self.assertEqual(set(result), {"smoke"})
                else:
                    with self.assertRaisesRegex(ValueError, "retirement candidate changed"):
                        CACHE.admission(self.api, CACHE.MAIN, keys, {"smoke": 500*self.MB},
                                        {"smoke": old["smoke"]}, rotate=True, commit=self.main_head)
                self.assertFalse(self.deleted)

    def test_live_restored_retirement_revalidates_unique_archive(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2)
        for mode in ("duplicate", "changed-size", "missing"):
            with self.subTest(mode=mode):
                self.entries.clear()
                self.deleted.clear()
                self.put(old["rust"], 900*self.MB)
                self.put(old["smoke"], 1200*self.MB)
                initial = [dict(e) for e in self.entries]
                if mode == "duplicate":
                    self.put(old["rust"], self.MB)
                elif mode == "changed-size":
                    self.entries[0]["size_in_bytes"] += self.MB
                else:
                    self.entries.pop(0)
                    self.put(old["standalone"], 900*self.MB)
                self.api.caches.side_effect = [initial, list(self.entries)]
                with self.assertRaisesRegex(ValueError, "retirement candidate changed"):
                    CACHE.admission(self.api, CACHE.MAIN, keys, {"rust": 800*self.MB},
                                    {"rust": old["rust"]}, rotate=True, commit=self.main_head)
                self.assertFalse(self.deleted)

    def test_live_primary_admission_records_existing_id_and_after_delete_stops(self):
        target = ("windows", "x86_64")
        old, keys = self.keys(target, 1), self.keys(target, 2)
        self.put(old["rust"], 300*self.MB)
        latest = self.put(self.keys(target, 3)["rust"], 800*self.MB)
        self.put(old["smoke"], 1000*self.MB)
        initial = [dict(e) for e in self.entries]
        self.entries[:] = [e for e in self.entries if e["id"] != latest]
        primary = self.put(keys["smoke"], 100*self.MB)
        self.api.caches.side_effect = [initial, list(self.entries)]
        result = CACHE.admission(self.api, CACHE.MAIN, keys, {"smoke": 500*self.MB},
                                 {"smoke": old["smoke"]}, rotate=True, commit=self.main_head)
        self.assertEqual(result["smoke"]["old_ids"], [primary])
        self.assertFalse(self.deleted)
        # Primary appears only after an ordinary retirement; do not authorize
        # a save or use the appearing archive as evidence of our own upload.
        self.entries[:] = initial
        before = list(self.entries)
        after = [e for e in before if e["id"] != before[0]["id"]]
        after.append(dict(id=999, key=keys["smoke"], ref=CACHE.MAIN,
                          version="v", created_at="999", size_in_bytes=self.MB))
        self.api.caches.side_effect = [before, before, after]
        with self.assertRaisesRegex(ValueError, "primary archive appeared after retirement"):
            CACHE.admission(self.api, CACHE.MAIN, keys, {"smoke": 500*self.MB},
                            {"smoke": old["smoke"]}, rotate=True, commit=self.main_head)
        self.assertEqual(self.deleted, [before[0]["id"]])

    def assert_upload_unconfirmed(self, state):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(CACHE.prepare_save(self.api, state), {})
        self.assertEqual(output.getvalue(),
                         "::warning::Cache upload not confirmed; subsequent uploads skipped\n")

    def test_unconfirmed_save_never_retires_a_second_family(self):
        target = ("windows", "x86_64")
        keys, old = self.keys(target, 2), self.keys(target, 1)
        old_ids = [self.put(old[k], n*self.MB) for k, n in zip(CACHE.KINDS, (900, 700, 650))]
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, self.slot_env(keys, old)), \
             patch.object(CACHE, "upload_bytes", return_value=800*self.MB) as probe:
            state = Path(temp)/"state"
            self.assertEqual(set(CACHE.prepare_save(self.api, state)), {"rust"})
            self.assert_upload_unconfirmed(state)
            self.assert_upload_unconfirmed(state)
            probe.assert_called_once()
            self.assertEqual(self.deleted, [old_ids[0]])

    def test_slot_rechecks_live_inventory_and_marks_interrupted_deletion(self):
        target = ("windows", "x86_64")
        keys, old = self.keys(target, 2), self.keys(target, 1)
        self.put(old["rust"], 900*self.MB)
        self.put(old["smoke"], 1200*self.MB)
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, self.slot_env(keys, old)), \
             patch.object(CACHE, "upload_bytes", return_value=800*self.MB):
            state = Path(temp)/"state"
            request = self.api.request.side_effect
            def interrupted(path, method="GET"):
                if method == "DELETE":
                    raise urllib.error.URLError("lost")
                return request(path, method)
            with patch.object(self.api, "request", side_effect=interrupted):
                with self.assertRaises(urllib.error.URLError):
                    CACHE.prepare_save(self.api, state)
            self.assert_upload_unconfirmed(state)
            self.assertFalse(self.deleted)
        self.entries.clear()
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, self.slot_env(keys, old)), \
             patch.object(CACHE, "upload_bytes", return_value=800*self.MB):
            # Admission must re-read inventory after measuring. A foreign
            # writer already over budget cannot be evicted or ignored.
            full = [{"key": "unmanaged", "size_in_bytes": 10*CACHE.GB, "ref": CACHE.MAIN,
                     "id": 100, "version": "v", "created_at": "1"}]
            self.api.caches.side_effect = [[], [], full, full, full, full, full]
            self.assertEqual(CACHE.prepare_save(self.api, Path(temp)/"state"), {})
            self.assertFalse(self.deleted)

    def test_oldest_family_priority_and_confirmed_fallback_reuse(self):
        target = ("windows", "x86_64")
        keys, old = self.keys(target, 2), self.keys(target, 1)
        # Oldest first, even when Rust is newer.
        for k, n in [("standalone", 600), ("smoke", 600), ("rust", 600)]:
            self.put(old[k], n*self.MB)
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, self.slot_env(keys, old)), \
             patch.object(CACHE, "upload_bytes", return_value=500*self.MB):
            state = Path(temp)/"state"
            for kind in ("standalone", "smoke", "rust"):
                self.assertEqual(set(CACHE.prepare_save(self.api, state)), {kind})
                self.put(keys[kind], 500*self.MB)
            self.assertEqual(CACHE.prepare_save(self.api, state), {})
            self.assertLessEqual(sum(e["size_in_bytes"] for e in self.entries), CACHE.BUDGET[target])

    def test_delete_visibility_retry_and_capacity_confirmation(self):
        target = ("windows", "x86_64")
        keys, old = self.keys(target, 2), self.keys(target, 1)
        for mode in ("delayed", "invisible", "capacity"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temp:
                self.entries.clear()
                self.deleted.clear()
                self.put(old["rust"], 900*self.MB)
                self.put(old["smoke"], 1200*self.MB)
                stale = list(self.entries)
                calls = 0
                def inventory(**kw):
                    nonlocal calls
                    if not self.deleted:
                        return list(self.entries)
                    calls += 1
                    if mode == "invisible" or mode == "delayed" and calls < 3:
                        return stale
                    if mode == "capacity":
                        return list(self.entries) + [{"key": "unmanaged", "id": 999,
                            "size_in_bytes": 9*CACHE.GB, "ref": CACHE.MAIN}]
                    return list(self.entries)
                self.api.caches.side_effect = inventory
                state = Path(temp)/"state"
                with patch.dict(os.environ, self.slot_env(keys, old)), \
                     patch.object(CACHE, "upload_bytes", return_value=800*self.MB), \
                     patch.object(CACHE.time, "sleep") as sleep:
                    if mode == "delayed":
                        self.assertEqual(set(CACHE.prepare_save(self.api, state)), {"rust"})
                    else:
                        with self.assertRaisesRegex(ValueError, "released capacity not confirmed"):
                            CACHE.prepare_save(self.api, state)
                        self.assertEqual(json.loads(state.read_text())["pending"], ["rust", None])
                        self.assert_upload_unconfirmed(state)
                    self.assertEqual(calls, 3)
                    self.assertEqual(sleep.call_count, 2)
                self.assertEqual(len(self.deleted), 1)

    def test_saved_entry_requires_unique_nonempty_archive(self):
        target = ("windows", "x86_64")
        key = self.keys(target, 2)["rust"]
        entry = {"key": key, "id": 5, "ref": CACHE.MAIN, "version": "v", "size_in_bytes": 1}
        base = save_base(key)
        self.assertEqual(CACHE.saved_entry([entry], CACHE.MAIN, base), entry)
        for size in (0, -1, None, True, "1", 1.0):
            self.assertIsNone(CACHE.saved_entry([dict(entry, size_in_bytes=size)], CACHE.MAIN, base))
        no_size = dict(entry)
        del no_size["size_in_bytes"]
        self.assertIsNone(CACHE.saved_entry([no_size], CACHE.MAIN, base))
        self.assertIsNone(CACHE.saved_entry([dict(entry, version="")], CACHE.MAIN, base))
        self.assertIsNone(CACHE.saved_entry([entry, dict(entry, id=6)], CACHE.MAIN, base))

    def test_stale_main_and_changed_head_never_publish_or_retire(self):
        target = ("windows", "x86_64")
        keys, old = self.keys(target, 2), self.keys(target, 1)
        self.put(old["rust"], 900*self.MB)
        self.put(old["smoke"], 1200*self.MB)
        self.put(old["standalone"], 50*self.MB)
        for mode in ("stale", "changed", "unavailable"):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temp:
                state = Path(temp)/"state"
                env = self.slot_env(keys, old)
                def measured(kind, limit):
                    self.main_head = f"{3:040x}"
                    return 800*self.MB
                request = self.api.request.side_effect
                def unavailable(path, method="GET"):
                    if path == "git/ref/heads/main" and mode == "unavailable":
                        raise urllib.error.URLError("unavailable")
                    return request(path, method)
                if mode == "stale":
                    self.main_head = f"{3:040x}"
                with patch.dict(os.environ, env), patch.object(CACHE, "upload_bytes", side_effect=measured) as probe, \
                     patch.object(self.api, "request", side_effect=unavailable):
                    with self.assertRaises((ValueError, urllib.error.URLError)):
                        CACHE.prepare_save(self.api, state)
                    if mode == "changed":
                        probe.assert_called_once()
                        self.assertEqual(json.loads(state.read_text())["pending"], ["rust", None])
                    else:
                        probe.assert_not_called()
                self.assertFalse(self.deleted)

    def test_non_main_entry_points_are_read_only_even_with_write_requested(self):
        target = ("windows", "x86_64")
        keys = self.keys(target, 2)
        for ref in ("refs/pull/123/merge", "refs/heads/feature", "refs/tags/v1"):
            with self.subTest(ref=ref), tempfile.TemporaryDirectory() as temp:
                self.put(self.keys(target, 1)["rust"], 900*self.MB, ref)
                self.api.reset_mock()
                state = Path(temp)/"state"
                with patch.dict(os.environ, self.slot_env(keys, {}, ref)), \
                     patch.object(CACHE, "upload_bytes") as probe:
                    self.assertEqual(CACHE.prepare_save(self.api, state), {})
                    self.api.caches.assert_not_called()
                    probe.assert_not_called()
                    self.assertFalse(state.exists())
                result = CACHE.maintain(self.api, ref, set(keys.values()), True)
                self.assertFalse(result["write"])
                self.assertEqual(result["deleted"], [])
                self.api.request.assert_not_called()

    def test_slot_cli_publishes_same_multiline_paths_as_measurement(self):
        target = ("windows", "x86_64")
        keys = self.keys(target, 2)
        paths = "C:/tmp/cache one\nC:/tmp/cache two\n"
        with tempfile.TemporaryDirectory() as temp:
            state, output = Path(temp)/"state", Path(temp)/"output"
            env = self.slot_env(keys, {"smoke": keys["smoke"], "standalone": keys["standalone"]})
            env.update(GITHUB_REPOSITORY="owner/repo", GITHUB_OUTPUT=str(output), RUST_PATHS=paths)
            with patch.dict(os.environ, env), patch.object(CACHE, "GitHub", return_value=self.api), \
                 patch.object(CACHE, "upload_bytes", return_value=100*self.MB) as probe, \
                 patch("sys.argv", ["ci-cache.py", "prepare-save", "--state", str(state)]):
                self.assertIsNone(CACHE.main())
                probe.assert_called_once_with(paths, CACHE.BUDGET[target])
            self.assertIn(f"kind=rust\nkey={keys['rust']}\n", output.read_text())
            self.assertIn(f"paths<<XBN_CACHE_PATHS\n{paths}XBN_CACHE_PATHS\n", output.read_text())
            self.assertEqual(json.loads(state.read_text())["pending"][1], save_base(keys["rust"]))

    def test_four_parallel_rotations_reserve_other_target_capacity(self):
        old, pending, sizes = {}, {}, {}
        for t in self.TARGETS:
            old[t], pending[t] = self.keys(t, 1), self.keys(t, 2)
            self.put(old[t]["rust"], 880*self.MB)
            self.put(old[t]["smoke"], 420*self.MB)
            self.put(old[t]["standalone"], 380*self.MB)
            sizes[t] = 900*self.MB
        self.put("unmanaged", 650*self.MB)
        all_original = {e["id"]: e for e in self.entries}
        for t in self.TARGETS:
            before = set(self.deleted)
            self.assertEqual(set(CACHE.admission(self.api, CACHE.MAIN, pending[t], {"rust": sizes[t]},
                                                 old[t], rotate=True, commit=self.main_head)), {"rust"})
            removed = set(self.deleted)-before
            self.assertTrue(all(CACHE.family(all_original[i]["key"]) == (*t, "rust") for i in removed))
        for t in self.TARGETS:
            self.put(pending[t]["rust"], sizes[t])
        self.assertLessEqual(sum(e["size_in_bytes"] for e in self.entries), 10*CACHE.GB)

    def test_single_rotation_preflight_bound_and_protection_randomized(self):
        rng = random.Random(302)
        for case in range(192):
            t = self.TARGETS[case % len(self.TARGETS)]
            ref = CACHE.MAIN if case % 3 else "refs/heads/feature"
            self.entries.clear()
            self.deleted.clear()
            k = rng.choice(CACHE.KINDS)
            keys, old = self.keys(t, 9), self.keys(t, 1)
            self.main_head = keys["rust"].rsplit("-", 1)[-1]
            matched = old if rng.random() < .8 else {}
            for generation in range(1, 5):
                for kind in CACHE.KINDS:
                    if rng.random() < .7:
                        self.put(self.keys(t, generation, rng.choice(["default", "old recipe"]))[kind],
                                 rng.randint(1, 800)*self.MB, rng.choice([CACHE.MAIN, ref, "refs/pull/123/merge"]))
            foreign = self.TARGETS[(case+1) % len(self.TARGETS)]
            self.put(self.keys(foreign, 1)["rust"], rng.randint(1, 2750)*self.MB)
            self.put("unmanaged", rng.randint(1, 500)*self.MB)
            size = rng.randint(1, 1200)*self.MB
            original = {e["id"]: e for e in self.entries}
            _, _, _, _, active, keep = CACHE.cache_space(self.api, ref, keys, matched)
            eligible = CACHE.restored_victim(ref, keys, matched, active, k)
            if eligible is None and ref == CACHE.MAIN and not matched.get(k):
                f = CACHE.family(keys[k])
                candidates = [e for e in active if e["ref"] == CACHE.MAIN and CACHE.family(e["key"]) == f]
                if candidates and all(not e["key"].startswith(keys[k].rsplit("-", 1)[0] + "-") for e in candidates):
                    # The generated cases have unique creation timestamps.
                    newest = max(candidates, key=lambda e: e["created_at"])
                    if sum(e["key"] == newest["key"] for e in candidates) == 1:
                        eligible = newest
            limit = CACHE.measurement_limit(self.api, ref, keys, matched, k)
            result = CACHE.admission(self.api, ref, keys, {k: size}, matched, lambda _: None, rotate=True, commit=self.main_head)
            self.assertEqual(bool(result), size <= limit)
            for i in self.deleted:
                entry = original[i]
                self.assertEqual(CACHE.family(entry["key"])[:2], t)
                if ref != CACHE.MAIN:
                    self.assertNotEqual(entry["ref"], CACHE.MAIN)
                if i in keep:
                    self.assertIsNotNone(eligible)
                    self.assertEqual(i, eligible["id"])

    def test_capacity_cutoff_and_pipeline_errors_reap_both_children(self):
        producer = [sys.executable, "-c",
                    "import sys; sys.stdout.buffer.write(b'x' * 4194304)"]
        consumer = [sys.executable, "-c",
                    "import sys,shutil; shutil.copyfileobj(sys.stdin.buffer,sys.stdout.buffer)"]
        valid_size = CACHE.reserved_upload_bytes(4194304)
        original = CACHE.subprocess.Popen
        for limit, expected in [(valid_size, valid_size), (valid_size - 1, None)]:
            with self.subTest(limit=limit):
                children = []
                def launch(*args, **kwargs):
                    child = original(*args, **kwargs)
                    children.append(child)
                    return child
                with patch.object(CACHE.subprocess, "Popen", side_effect=launch):
                    self.assertEqual(CACHE.measure_archive(producer, consumer, limit), expected)
                self.assertEqual(len(children), 2)
                self.assertTrue(all(p.poll() is not None and p.stdout.closed for p in children))
        for commands in [
            ([sys.executable, "-c", "raise SystemExit(7)"], consumer),
            (producer, [sys.executable, "-c", "raise SystemExit(7)"]),
        ]:
            children = []
            def launch(*args, **kwargs):
                child = original(*args, **kwargs)
                children.append(child)
                return child
            with patch.object(CACHE.subprocess, "Popen", side_effect=launch):
                with self.assertRaisesRegex(ValueError, "measurement failed"):
                    CACHE.measure_archive(*commands, None)
            self.assertEqual(len(children), 2)
            self.assertTrue(all(p.poll() is not None and p.stdout.closed for p in children))
        children = []
        def missing_compressor(*args, **kwargs):
            if children:
                raise FileNotFoundError("compressor")
            child = original(*args, **kwargs)
            children.append(child)
            return child
        with patch.object(CACHE.subprocess, "Popen", side_effect=missing_compressor):
            with self.assertRaises(FileNotFoundError):
                CACHE.measure_archive(producer, consumer, None)
        self.assertEqual(len(children), 1)
        self.assertIsNotNone(children[0].poll())
        self.assertTrue(children[0].stdout.closed)

    @unittest.skipUnless(shutil.which("zstd"), "zstd is required for an archive probe")
    def test_measured_tar_accounts_for_current_data_and_header_overhead(self):
        with tempfile.TemporaryDirectory() as temp:
            p = Path(temp)/"user data"
            p.mkdir()
            q = p/"newfile"
            q.write_bytes(b"X" * 2_000_000)
            compressed = CACHE.upload_bytes(str(p))
            q.write_bytes(os.urandom(2_000_000))
            random_size = CACHE.upload_bytes(str(p))
            self.assertIsNone(CACHE.upload_bytes(str(p), compressed))
            self.assertLess(compressed, random_size)
            self.assertGreater(random_size, 2_000_000 * 1.1 + 1024**2)
            with self.assertRaises(ValueError):
                CACHE.upload_bytes(str(p/"missing"))

    def test_all_save_actions_check_budget_and_share_paths_with_probe(self):
        for system in ("ci", "macos", "windows"):
            source = (ROOT / f".github/workflows/{system}.yml").read_text()
            self.assertIn("queue: max", source)
            self.assertIn("group: xbn-cache-", source)
            self.assertNotIn("cancel-in-progress: true", source)
            steps = re.split(r"(?m)^      - ", source)[1:]
            gates = [s for s in steps if "ci-cache.py prepare-save --state" in s]
            saves = [s for s in steps if "uses: actions/cache/save@" in s]
            self.assertEqual(len(gates), 3)
            self.assertEqual(len(saves), 3)
            for i, (gate, save) in enumerate(zip(gates, saves), 1):
                self.assertIn("if: success() && env.CACHE_WRITE == 'true'", gate)
                self.assertIn(f"steps.admission-{i}.outputs.key != ''", save)
                self.assertIn(f"path: ${{{{ steps.admission-{i}.outputs.paths }}}}", save)
                self.assertIn(f"key: ${{{{ steps.admission-{i}.outputs.key }}}}", save)
                self.assertIn("continue-on-error: true", save)
                self.assertIn(f"id: save-{i}", save)
                for kind in CACHE.KINDS:
                    self.assertIn(f"(steps.save-{i}.outcome == 'success' && steps.admission-{i}.outputs.{kind})", source)
                    self.assertIn(f"{kind.upper()}_PATHS: *{kind}_paths", gates[0])
                self.assertLess(steps.index(gate), steps.index(save))
                if i < 3:
                    self.assertLess(steps.index(save), steps.index(gates[i]))
                    self.assertIn("env: *cache_upload_env", gates[i])


class NativeCachePolicyTest(unittest.TestCase):
    TARGETS = (("macos", "arm64"), ("windows", "x86_64"))

    def test_sccache_upgrade_changes_native_restore_prefixes(self):
        for system, arch in self.TARGETS:
            with self.subTest(system=system, arch=arch):
                with patch.dict(os.environ, SCCACHE_VERSION="v0.20.0"):
                    original = CACHE.native_identities(ROOT, system, arch, "same-sdk", "a" * 40)
                    linux = CACHE.identities(ROOT, "arm64", "same-image", "a" * 40)
                with patch.dict(os.environ, SCCACHE_VERSION="v0.21.0"):
                    upgraded = CACHE.native_identities(ROOT, system, arch, "same-sdk", "a" * 40)
                    next_commit = CACHE.native_identities(ROOT, system, arch, "same-sdk", "b" * 40)
                    self.assertEqual(linux, CACHE.identities(ROOT, "arm64", "same-image", "a" * 40))
                for kind in ("rust", "smoke"):
                    prefix, key = f"{kind}-prefix", f"{kind}-key"
                    self.assertNotEqual(original[prefix], upgraded[prefix])
                    self.assertNotEqual(original[key], upgraded[key])
                    self.assertFalse(original[key].startswith(upgraded[prefix]))
                    self.assertEqual(CACHE.family(original[key]), CACHE.family(upgraded[key]))
                    self.assertEqual(upgraded[prefix], next_commit[prefix])
                    self.assertNotEqual(upgraded[key], next_commit[key])

    def test_missing_sccache_version_uses_empty_identity(self):
        for system, arch in self.TARGETS:
            with self.subTest(system=system, arch=arch), patch.dict(os.environ):
                os.environ.pop("SCCACHE_VERSION", None)
                missing = CACHE.native_identities(ROOT, system, arch, "same-sdk", "a" * 40)
                os.environ["SCCACHE_VERSION"] = ""
                self.assertEqual(missing, CACHE.native_identities(ROOT, system, arch, "same-sdk", "a" * 40))
                os.environ["SCCACHE_VERSION"] = "v0.20.0"
                self.assertNotEqual(missing, CACHE.native_identities(ROOT, system, arch, "same-sdk", "a" * 40))

    def test_native_compatibility_and_restore_states(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("Cargo.toml", "rust-toolchain.toml"):
                shutil.copyfile(ROOT / name, root / name)
            (root / "scripts").mkdir()
            shutil.copyfile(ROOT / "scripts/build-windows-standalone.py", root / "scripts/build-windows-standalone.py")
            shutil.copyfile(ROOT / "scripts/build-cached-windows.py", root / "scripts/build-cached-windows.py")
            shutil.copytree(ROOT / "scripts", root / "scripts", dirs_exist_ok=True)
            manifest = (root / "Cargo.toml").read_text()
            for system, arch in self.TARGETS:
                with self.subTest(system=system, arch=arch):
                    (root / "Cargo.toml").write_text(manifest)
                    original = CACHE.native_identities(root, system, arch, "sdk/compiler-one", "a" * 40)
                    for name, content in (
                        ("Cargo.toml", re.sub(r'(?m)^version = "[^"]+"', 'version = "9.9.9"', manifest, count=1)),
                        ("Cargo.lock", "different dependency resolution"),
                        ("source.rs", "changed source"),
                        ("crates/xbn/Cargo.toml", '[dependencies]\nnew-package = "1.0"'),
                    ):
                        path = root / name
                        path.parent.mkdir(parents=True, exist_ok=True)
                        path.write_text(content)
                        changed = CACHE.native_identities(root, system, arch, "sdk/compiler-one", "b" * 40)
                        for kind in ("rust", "smoke"):
                            primary = changed[f"{kind}-key"]
                            self.assertEqual(original[f"{kind}-prefix"], changed[f"{kind}-prefix"], name)
                            self.assertEqual(CACHE.restore_result(primary, primary), "exact")
                            self.assertEqual(CACHE.restore_result(primary, original[f"{kind}-key"]), "prefix")
                            self.assertEqual(CACHE.restore_result(primary, ""), "cold")
                            self.assertTrue(original[f"{kind}-key"].startswith(changed[f"{kind}-prefix"]))
                    self.assertEqual(changed, CACHE.native_identities(root, system, arch, "sdk/compiler-one", "b" * 40))
                    self.assertNotEqual(changed["rust-prefix"], CACHE.native_identities(root, system, arch, "sdk/compiler-two", "b" * 40)["rust-prefix"])
                    for name in ("Cargo.toml", "rust-toolchain.toml"):
                        path = root / name
                        saved = path.read_text()
                        path.write_text(saved.replace('lto = "thin"', 'lto = "fat"') if name == "Cargo.toml" else saved + "\n# different toolchain\n")
                        self.assertNotEqual(changed["smoke-prefix"], CACHE.native_identities(root, system, arch, "sdk/compiler-one", "b" * 40)["smoke-prefix"])
                        path.write_text(saved)
                    with patch.dict(os.environ, RUSTFLAGS="-C opt-level=1"):
                        self.assertNotEqual(changed["smoke-prefix"], CACHE.native_identities(root, system, arch, "sdk/compiler-one", "b" * 40)["smoke-prefix"])

    def test_invalid_native_identities(self):
        for system, arch, environment, commit in (
            ("windows", "arm64", "msvc", "a" * 40),
            ("macos", "amd64", "sdk", "a" * 40),
            ("macos", "x86_64", "sdk", "a" * 40),
            ("macos", "arm64", "", "a" * 40),
            ("macos", "arm64", "sdk", "not-a-commit"),
        ):
            with self.subTest(system=system, arch=arch, environment=environment, commit=commit):
                with self.assertRaises(ValueError):
                    CACHE.native_identities(ROOT, system, arch, environment, commit)

    def test_retention_is_scoped_to_os_cpu_kind_and_ref(self):
        entries = []
        for system, arch in self.TARGETS:
            for kind in ("rust", "smoke"):
                for generation in range(1, 5):
                    entry = CachePolicyTest.entry(len(entries) + 1)
                    entry["key"] = f"{system}-{kind}-v1-{arch}-release-track-allocations-" + "a"*24 + f"-{generation:040x}"
                    entries.append(entry)
        closed_entries = [dict(entries[offset * 8], id=102 + offset, ref="refs/pull/10/merge")
                          for offset in range(len(self.TARGETS))]
        entries += [CachePolicyTest.entry(100),
                    dict(entries[0], id=101, ref="refs/heads/other"), *closed_entries]

        class Inventory:
            def __init__(self):
                self.entries = entries[:]
                self.deleted = []
                self.pull_queries = []
            def caches(self):
                return self.entries
            def request(self, path, method="GET"):
                if path.startswith("pulls/"):
                    self.pull_queries.append(path)
                    return {"state": "closed"}
                self.assert_delete(path, method)
            def assert_delete(self, path, method):
                if method != "DELETE":
                    raise AssertionError(method)
                cache_id = int(path.rsplit("/", 1)[-1])
                self.deleted.append(cache_id)
                self.entries = [e for e in self.entries if e["id"] != cache_id]

        for offset, (system, arch) in enumerate(self.TARGETS):
            for kind_offset in (0, 4):
                with self.subTest(system=system, arch=arch, kind=kind_offset):
                    current = entries[offset * 8 + kind_offset + 3]
                    api = Inventory()
                    result = CACHE.maintain(api, CACHE.MAIN, {current["key"]}, True,
                                            save_bases=[save_base(current["key"])])
                    expected = {e["id"] for e in entries[offset * 8 + kind_offset:offset * 8 + kind_offset + 2]}
                    expected.update(e["id"] for e in entries if e["ref"] == "refs/pull/10/merge" and CACHE.family(e["key"]) == CACHE.family(current["key"]))
                    self.assertEqual(set(api.deleted), expected)
                    self.assertTrue(all(CACHE.family(e["key"]) == CACHE.family(current["key"]) for e in result["before"]["entries"]))
                    self.assertIn(current, api.entries)
                    # An unpublished snapshot must not prune current-branch generations.
                    api = Inventory()
                    CACHE.maintain(api, "refs/heads/main", {current["key"] + "-missing"}, True)
                    self.assertTrue(all(e["ref"] != "refs/heads/main" for e in entries if e["id"] in api.deleted))
                    api = Inventory()
                    CACHE.maintain(api, "refs/heads/main", {current["key"]}, False)
                    self.assertEqual(api.deleted, [])
                    self.assertEqual(api.pull_queries, [])

    def test_inventory_queries_only_requested_os(self):
        for system, _ in self.TARGETS:
            api = CACHE.GitHub("owner/repo", system)
            with patch.object(api, "request", return_value={"total_count": 0, "actions_caches": []}) as request:
                api.caches()
                self.assertEqual(request.call_args.kwargs["key"], f"{system}-")

    def test_phase_measurement_failures_preserve_command_status(self):
        with tempfile.TemporaryDirectory() as directory:
            metrics = Path(directory)
            blocked = metrics / "not-a-directory"
            blocked.write_text("blocked")
            for destination in (metrics, blocked):
                for status in (0, 23):
                    with self.subTest(destination=destination, status=status):
                        result = subprocess.run([
                            sys.executable, str(ROOT / "scripts/ci-cache.py"), "run",
                            "--metrics", str(destination), "--phase", "native probe", "--",
                            sys.executable, "-c", f"import sys; sys.exit({status})",
                        ], capture_output=True, text=True)
                        self.assertEqual(result.returncode, status, result.stderr)
                        if destination == blocked:
                            self.assertIn("::warning::Phase timing unavailable", result.stderr)
            rows = (metrics / "phases.tsv").read_text().splitlines()
            self.assertEqual([int(row.split("\t")[2]) for row in rows], [0, 23])

    def test_measurements_and_summary_failures_are_nonfatal(self):
        with tempfile.TemporaryDirectory() as directory:
            metrics = Path(directory)
            cache = metrics / "cache"
            cache.mkdir()
            (cache / "artifact").write_bytes(b"a" * 2048)
            def fake_sccache(command, **kwargs):
                if command[1] == "--show-stats":
                    kwargs["stdout"].write("Cache hits 7\nCache misses 3\n")
                return subprocess.CompletedProcess(command, 0)
            with patch.object(CACHE.subprocess, "run", side_effect=fake_sccache) as calls:
                CACHE.measure(metrics, [cache])
                self.assertEqual([c.args[0][1] for c in calls.call_args_list], ["--show-stats", "--stop-server"])
            self.assertIn(f"2\t{cache}", (metrics / "cache-kib.tsv").read_text())
            blocked = metrics / "blocked"
            blocked.write_text("cannot write metrics here")
            with patch.object(CACHE.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)) as calls:
                with self.assertRaises(OSError):
                    CACHE.measure(blocked, [cache])
                self.assertEqual(calls.call_args.args[0], ["sccache", "--stop-server"])
            output = io.StringIO()
            inventory = {"before": {"count": 3, "bytes": 300}, "after": {"count": 2, "bytes": 200}, "deleted": [{"id": 1}], "write": True}
            (metrics / "cache-inventory.json").write_text(json.dumps(inventory))
            with patch.dict(os.environ, RUST_KEY="new", RUST_MATCH="new", SMOKE_KEY="new", SMOKE_MATCH=""), contextlib.redirect_stdout(output):
                CACHE.summary(metrics)
            for expected in ("**exact**", "**cold**", "Save key: `new`", "Restored key: `new`", "hits: 7; misses: 3", "| before | 3 | 300 |", "| after | 2 | 200 |"):
                self.assertIn(expected, output.getvalue())
            for failure in (OSError("sccache unavailable"), subprocess.CalledProcessError(7, "sccache")):
                with patch("sys.argv", ["ci-cache.py", "measure", "--metrics", str(metrics), str(cache)]), patch.object(CACHE.subprocess, "run", side_effect=[failure, subprocess.CompletedProcess([], 0)]) as calls, contextlib.redirect_stderr(io.StringIO()):
                    CACHE.main()
                    self.assertEqual(calls.call_count, 2)
                    self.assertEqual(calls.call_args.args[0], ["sccache", "--stop-server"])
            for command in ("measure", "summary"):
                with patch("sys.argv", ["ci-cache.py", command, "--metrics", str(metrics), *([str(cache)] if command == "measure" else [])]), patch.object(CACHE.subprocess, "run", side_effect=OSError("sccache unavailable")), contextlib.redirect_stderr(io.StringIO()):
                    if command == "summary":
                        (metrics / "phases.tsv").write_text("malformed timing")
                    with contextlib.redirect_stdout(io.StringIO()):
                        CACHE.main()


class WindowsStandaloneCacheTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="xbn-standalone-cache-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in ("Cargo.toml", "rust-toolchain.toml", "scripts/build-windows-standalone.py", "scripts/build-cached-windows.py"):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, path)

        shutil.copytree(ROOT / "scripts", self.root / "scripts", dirs_exist_ok=True)

    def keys(self, commit="a" * 40, environment="same SDK and compilers"):
        return CACHE.native_identities(self.root, "windows", "x86_64", environment, commit)

    def test_later_commits_restore_only_compatible_standalone_builds(self):
        original = self.keys()
        prefix = original["standalone-prefix"]
        for name in ("source.rs", "Cargo.lock"):
            (self.root / name).write_text("changed source or dependencies")
        following = self.keys("b" * 40)
        self.assertEqual(prefix, following["standalone-prefix"])
        self.assertTrue(original["standalone-key"].startswith(following["standalone-prefix"]))
        self.assertNotEqual(original["standalone-key"], following["standalone-key"])
        for kind in ("rust", "smoke"):
            self.assertFalse(original[f"{kind}-key"].startswith(prefix))
        self.assertEqual(CACHE.family(original["standalone-key"]), ("windows", "x86_64", "standalone"))
        self.assertNotEqual(prefix, self.keys(environment="different SDK")["standalone-prefix"])
        self.assertNotEqual(prefix, CACHE.native_identities(self.root, "macos", "arm64", "sdk", "a" * 40)["standalone-prefix"])

    def test_recipe_changes_invalidate_only_standalone_cache(self):
        original = self.keys()
        recipe = self.root / "scripts/build-windows-standalone.py"
        saved = recipe.read_text()
        for before, after in (("x86_64-pc-windows-gnu", "aarch64-pc-windows-gnullvm"),
                              ("--release", "--profile=dev"),
                              ("-Ctarget-feature=+crt-static", "-Ctarget-feature=-crt-static"),
                              ('"--", "--print"', '"--features", "track-allocations", "--", "--print"')):
            with self.subTest(setting=before):
                self.assertIn(before, saved)
                recipe.write_text(saved.replace(before, after))
                changed = self.keys()
                self.assertNotEqual(original["standalone-prefix"], changed["standalone-prefix"])
                for kind in ("rust", "smoke"):
                    self.assertEqual(original[f"{kind}-key"], changed[f"{kind}-key"])
        recipe.write_text(saved)
        mirror = self.root / "scripts/build-cached-windows.py"
        mirror_saved = mirror.read_text()
        mirror.write_text(mirror_saved + "\n# changed source synchronization\n")
        changed = self.keys()
        self.assertNotEqual(original["standalone-prefix"], changed["standalone-prefix"])
        for kind in ("rust", "smoke"):
            self.assertEqual(original[f"{kind}-key"], changed[f"{kind}-key"])
        mirror.write_text(mirror_saved)
        with patch.dict(os.environ, CARGO_ENCODED_RUSTFLAGS="-Copt-level=1"):
            self.assertNotEqual(original["standalone-prefix"], self.keys()["standalone-prefix"])
        manifest = self.root / "Cargo.toml"
        manifest.write_text(manifest.read_text().replace('lto = "thin"', 'lto = "fat"'))
        self.assertNotEqual(original["standalone-prefix"], self.keys()["standalone-prefix"])

    def test_standalone_retention_is_opt_in_and_keeps_a_fallback(self):
        prefix = self.keys()["standalone-prefix"]
        entries = [dict(CachePolicyTest.entry(i), key=prefix + f"{i:040x}") for i in range(1, 5)]
        current = entries[-1]["key"]
        normal = CACHE.native_identities(ROOT, "windows", "x86_64", "sdk", "a" * 40)
        entries += [dict(CachePolicyTest.entry(10), key=normal["smoke-key"])]
        class Inventory:
            def __init__(self):
                self.entries = entries[:]
                self.deleted = []
            def caches(self):
                return self.entries
            def request(self, path, method="GET"):
                if method != "DELETE":
                    raise AssertionError((path, method))
                number = int(path.rsplit("/", 1)[-1])
                self.deleted.append(number)
                self.entries = [entry for entry in self.entries if entry["id"] != number]
        normal_keys = {normal["rust-key"], normal["smoke-key"]}
        disabled = Inventory()
        CACHE.maintain(disabled, "refs/heads/main", normal_keys, True)
        self.assertEqual(disabled.deleted, [])
        enabled = Inventory()
        CACHE.maintain(enabled, CACHE.MAIN, normal_keys | {current}, True, save_bases=[save_base(current)])
        self.assertEqual(set(enabled.deleted), {1, 2})
        self.assertEqual({entry["id"] for entry in enabled.entries}, {3, 4, 10})
        read_only = Inventory()
        CACHE.maintain(read_only, "refs/heads/main", normal_keys | {current}, False)
        self.assertEqual(read_only.deleted, [])
        unpublished = Inventory()
        CACHE.maintain(unpublished, "refs/heads/main", normal_keys | {current + "-missing"}, True)
        self.assertEqual(unpublished.deleted, [])

    def test_maintenance_cli_accepts_existing_and_additional_keys(self):
        for protected in (("rust", "smoke"), ("rust", "smoke", "standalone")):
            argv = ["ci-cache.py", "maintain", "--os", "windows", "--ref", "refs/heads/main",
                    "--protected", *protected, "--metrics", str(self.root / "metrics")]
            with self.subTest(protected=protected), patch("sys.argv", argv), \
                    patch.dict(os.environ, GITHUB_REPOSITORY="owner/repo"), \
                    patch.object(CACHE, "maintain", return_value={}) as maintain:
                CACHE.main()
                self.assertEqual(maintain.call_args.args[2], set(protected))
                self.assertFalse(maintain.call_args.args[3])

    def test_standalone_summary_reports_match_or_disabled(self):
        for enabled, matched, state in (("true", "", "cold"), ("true", "old", "prefix"),
                                         ("true", "new", "exact"), ("false", "", "disabled")):
            with self.subTest(state=state), patch.dict(os.environ, STANDALONE_KEY="new",
                    STANDALONE_MATCH=matched, STANDALONE_CACHE_ENABLED=enabled):
                output = io.StringIO()
                with contextlib.redirect_stdout(output):
                    CACHE.summary(self.root)
                self.assertIn(f"Standalone cache: **{state}**", output.getvalue())

    def test_workflow_isolates_standalone_restore_save_and_verification(self):
        source = (ROOT / ".github/workflows/windows.yml").read_text()
        standalone_input = source.split("      standalone-cache:\n", 1)[1].split("\n\n", 1)[0]
        self.assertIn("default: true", standalone_input)
        self.assertIn("STANDALONE_CACHE_ENABLED: ${{ toJSON(inputs.restore-cache) != 'false' && toJSON(inputs.standalone-cache) != 'false' }}", source)
        steps = re.split(r"(?m)^      - ", source)[1:]
        restore = next(s for s in steps if "id: standalone-cache" in s)
        save = next(s for s in steps if s.startswith("name: Save cache 1"))
        for step in (restore, save):
            if step is save:
                self.assertIn("steps.admission-1.outputs.paths", step)
                continue
            self.assertIn("env.STANDALONE_CACHE_ENABLED == 'true'", step)
            self.assertIn("outputs.standalone-key", step)
            self.assertIn("path: &standalone_paths", step)
            for directory in ("release", "x86_64-pc-windows-gnu/release", "x86_64-pc-windows-msvc/release",
                              "source", "standalone-inputs"):
                self.assertIn("${{ env.XBN_STANDALONE_TARGET_DIR }}/" + directory + "\n", step)
            self.assertNotIn("/debug", step)
            self.assertNotIn("/standalone\n", step)
        maintenance = next(s for s in steps if "ci-cache.py maintain" in s)
        self.assertIn("if ($env:STANDALONE_CACHE_ENABLED -eq 'true') { $protected += $env:STANDALONE_KEY; $exclude = @() }", maintenance)
        self.assertIn("--protected @protected", maintenance)
        self.assertIn("standalone-cache.outputs.cache-matched-key", source)
        self.assertLess(steps.index(restore), next(i for i, s in enumerate(steps) if "scripts/build-cached-windows.py" in s))
        self.assertGreater(steps.index(save), next(i for i, s in enumerate(steps) if s.startswith("name: Test standalone compiler")))


class UnixStandaloneCacheTest(unittest.TestCase):
    def test_keys_separate_targets_profiles_recipes_and_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("Cargo.toml", "rust-toolchain.toml", "compose.yaml"):
                shutil.copyfile(ROOT / name, root / name)
            shutil.copytree(ROOT / "scripts", root / "scripts")
            def identities(system, arch, commit="a" * 40):
                if system == "linux":
                    return CACHE.identities(root, arch, "same-image", commit)
                return CACHE.native_identities(root, system, arch, "same-sdk", commit)
            targets = (("linux", "arm64"), ("linux", "amd64"), ("macos", "arm64"))
            keys = [identities(*target) for target in targets]
            self.assertEqual(len({k["standalone-prefix"] for k in keys}), 3)
            for (system, arch), initial in zip(targets, keys):
                with self.subTest(system=system, arch=arch):
                    self.assertEqual(CACHE.family(initial["standalone-key"]), (system, arch, "standalone"))
                    following = identities(system, arch, "b" * 40)
                    self.assertEqual(initial["standalone-prefix"], following["standalone-prefix"])
                    for name in ("build_cache.py", "build-cached-standalone.py",
                                 "build-linux-standalone.sh" if system == "linux" else "package-macos-bundle.py"):
                        recipe = root / "scripts" / name
                        previous = recipe.read_text()
                        recipe.write_text(previous + "\n# changed recipe\n")
                        changed = identities(system, arch)
                        self.assertNotEqual(initial["standalone-key"], changed["standalone-key"])
                        self.assertEqual(initial["rust-key"], changed["rust-key"])
                        self.assertEqual(initial["smoke-key"], changed["smoke-key"])
                        recipe.write_text(previous)
                    for name in ("CARGO_ENCODED_RUSTFLAGS", "CARGO_PROFILE_DISTRIBUTION_RUNTIME_LTO", "CC_aarch64_unknown_linux_musl", "SDKROOT"):
                        with patch.dict(os.environ, {name: "different-condition"}):
                            self.assertNotEqual(initial["standalone-key"], identities(system, arch)["standalone-key"], name)

    def test_disabled_standalone_archives_are_excluded_from_all_maintenance(self):
        entries = [dict(CachePolicyTest.entry(i, ref="refs/pull/10/merge"),
                        key="linux-standalone-v1-arm64-" + "a"*24 + f"-{i:040x}") for i in range(1, 4)]
        entries += [CachePolicyTest.entry(4)]
        class Inventory:
            def caches(self):
                return entries
            def request(self, *args, **kwargs):
                raise AssertionError("disabled standalone cache must not be queried or deleted")
        result = CACHE.maintain(Inventory(), "refs/heads/main", {entries[-1]["key"]}, True,
                                excluded=("standalone",))
        self.assertEqual(result["before"]["entries"], [entries[-1]])
        self.assertEqual(result["deleted"], [])

    def test_unix_workflows_gate_new_cache_and_keep_full_verification(self):
        for system in ("ci", "macos"):
            source = (ROOT / f".github/workflows/{system}.yml").read_text()
            steps = re.split(r"(?m)^      - ", source)[1:]
            restore = next(s for s in steps if "id: standalone-cache" in s)
            save = next(s for s in steps if s.startswith("name: Save cache 1"))
            for step in (restore, save):
                if step is save:
                    self.assertIn("steps.admission-1.outputs.paths", step)
                    continue
                self.assertIn("env.STANDALONE_CACHE_ENABLED == 'true'", step)
                self.assertIn("outputs.standalone-key", step)
                self.assertIn("path: &standalone_paths", step)
                self.assertIn("/source\n", step)
                self.assertRegex(step, r"xbn-standalone-target/distribution-runtime\n|XBN_STANDALONE_TARGET_DIR \}\}/distribution-runtime\n")
                self.assertNotIn("/debug", step)
                self.assertNotIn("/standalone\n", step)
            self.assertIn("env.CACHE_WRITE == 'true'", save)
            maintenance = next(s for s in steps if "ci-cache.py maintain" in s)
            self.assertIn("exclude=(--exclude standalone)", maintenance)
            self.assertIn('protected+=("$STANDALONE_KEY")', maintenance)
            self.assertIn('"${exclude[@]}"', maintenance)
            self.assertIn("inputs.restore-cache", source)
            self.assertIn("inputs.standalone-cache", source)
            self.assertIn("STANDALONE_MATCH", source)
            self.assertIn("STANDALONE_KEY", source)
            if system == "ci":
                self.assertIn("github.ref == 'refs/heads/main'", source)
                self.assertIn("git ls-files --cached -z", source)
                self.assertIn('tracked-files:/tracked-files:ro', source)
                self.assertIn('xbn-standalone-target:/standalone-target', source)
                runner = (ROOT / "scripts/test-linux.sh").read_text()
                self.assertIn("cp -R /source/.github", runner)
                self.assertIn("cargo test --workspace --locked", runner)
                self.assertIn("sh tests/linux-smoke.sh", runner)
                self.assertIn("scripts/build-cached-standalone.py", runner)
                self.assertIn('tests/linux-standalone.sh "${XBN_STANDALONE_TARGET_DIR:-target}/standalone/xbn"', runner)
            else:
                self.assertIn("XBN_STANDALONE_TARGET_DIR/source", restore.replace("${{ env.XBN_STANDALONE_TARGET_DIR }}", "XBN_STANDALONE_TARGET_DIR"))
                self.assertIn("scripts/build-cached-standalone.py", source)
                self.assertIn("tests/macos-standalone.sh", source)
                builder = (ROOT / "scripts/build-macos-standalone.sh").read_text()
                for required in ("Standalone SDK link probe", "package-macos-bundle.py", "codesign --verify --strict", "XBN_MACOS_BUNDLE"):
                    self.assertIn(required, builder)


class NativeWorkflowTest(unittest.TestCase):
    def test_native_cache_lifecycle_and_verification(self):
        for system in ("macos", "windows"):
            with self.subTest(system=system):
                source = (ROOT / f".github/workflows/{system}.yml").read_text()
                self.assertIn("  workflow_dispatch:\n    inputs:\n      restore-cache:", source)
                self.assertIn("  push:\n    branches: [main]\n", source)
                self.assertNotRegex(source, r"(?m)^  pull_request:")
                self.assertIn("actions: write", source)
                self.assertIn("SCCACHE_CACHE_SIZE: 1G", source)
                self.assertRegex(source, r"(?m)^      SCCACHE_VERSION: v\S+$")
                self.assertIn("version: ${{ env.SCCACHE_VERSION }}", source)
                self.assertRegex(source, r"workflow_call:\n    inputs:\n      cache-read-only:\n        type: boolean\n        default: false")
                self.assertIn("CACHE_WRITE: ${{ github.ref == 'refs/heads/main' && toJSON(inputs.restore-cache) != 'false' && !inputs.cache-read-only }}", source)
                steps = re.split(r"(?m)^      - ", source)[1:]
                restores = [s for s in steps if "uses: actions/cache/restore@" in s]
                saves = [s for s in steps if "uses: actions/cache/save@" in s]
                expected = 3
                self.assertEqual(len(restores), expected)
                self.assertEqual(len(saves), expected)
                self.assertNotIn("uses: actions/cache@", source)
                for step in restores:
                    if "id: standalone-cache" in step:
                        self.assertIn("if: env.STANDALONE_CACHE_ENABLED == 'true'", step)
                    else:
                        self.assertIn("if: toJSON(inputs.restore-cache) != 'false'", step)
                    self.assertRegex(step, r"restore-keys: \|\n            \$\{\{ steps.cache-identity.outputs\.(rust|smoke|standalone)-prefix \}\}")
                for step in saves:
                    self.assertIn("if: success() && env.CACHE_WRITE == 'true'", step)
                    self.assertIn("outputs.key != ''", step)
                maintenance = next(s for s in steps if "ci-cache.py maintain" in s)
                self.assertIn(f"maintain --os {system}", maintenance)
                self.assertIn("if: always() && !inputs.cache-read-only", maintenance)
                for token in ("CACHE_WRITE", "VERIFICATION_STATUS", "success", "--write", "--protected", "RUST_KEY", "SMOKE_KEY"):
                    self.assertIn(token, maintenance)
                for operation in ("ci-cache.py maintain", "ci-cache.py measure", "ci-cache.py summary"):
                    step = next(s for s in steps if operation in s)
                    self.assertIn("if: always()", step)
                    self.assertIn("continue-on-error: true", step)
                summary = next(s for s in steps if "ci-cache.py summary" in s)
                for token in ("RUST_MATCH", "RUST_KEY", "SMOKE_MATCH", "SMOKE_KEY", "GITHUB_STEP_SUMMARY"):
                    self.assertIn(token, summary)
                last_restore = max(i for i, s in enumerate(steps) if "uses: actions/cache/restore@" in s and "id: standalone-cache" not in s)
                first_save = min(i for i, s in enumerate(steps) if "uses: actions/cache/save@" in s)
                verify = "\n".join(steps[last_restore + 1:first_save])
                self.assertIn("cargo test --workspace --locked", verify)
                self.assertIn("--phase 'Local standalone build'", verify)
                self.assertIn("--phase 'Local standalone verification'", verify)
                self.assertIn("scripts/build-cached-standalone.py" if system == "macos" else "scripts/build-cached-windows.py", verify)
                self.assertNotIn("actions/upload-artifact@", source)
                self.assertNotIn("gh release", source)
                if system == "macos":
                    self.assertIn("sh tests/smoke.sh", verify)
                    self.assertIn("XBN_SMOKE_TARGET_DIR=%s/xbn-smoke-target", source)
                    self.assertIn("--show-sdk-build-version", source)
                    self.assertIn("arch: arm64", source)
                    self.assertNotIn("arch: x86_64", source)
                    self.assertNotIn("macos-15-intel", source)
                    self.assertIn('tests/macos-standalone.sh "$XBN_STANDALONE_TARGET_DIR/standalone/xbn"', verify)
                else:
                    mingw = next(s for s in steps if "uses: msys2/setup-msys2@" in s)
                    self.assertIn("cache: false", mingw)
                    self.assertIn('--target-dir "$env:XBN_SMOKE_TARGET_DIR"', verify)
                    self.assertIn("--features xb-runtime/track-allocations", verify)
                    self.assertIn('$env:XBN_SMOKE_TARGET_DIR/x86_64-pc-windows-msvc/release/xbn.exe', verify)
                    self.assertIn('VCToolsVersion.default.txt', source)
                    self.assertIn('gcc.exe" --version', source)
                    self.assertIn('ld.lld.exe" --version', source)
                    # The standalone build has a separate directory from smoke and workspace builds.
                    distribution = next(s for s in steps if "scripts/build-cached-windows.py" in s)
                    self.assertIn("CARGO_TARGET_DIR: ${{ env.XBN_STANDALONE_TARGET_DIR }}", distribution)
                    self.assertNotIn("CARGO_TARGET_DIR:", source.split("    steps:", 1)[0])
                    self.assertIn('"$env:XBN_STANDALONE_TARGET_DIR/standalone/xbn.exe"', verify)
                    self.assertIn("$env:Path =", verify)
                    self.assertIn("Remove-Item Env:LIB, Env:LIBPATH, Env:XBN_RUNTIME", verify)
                    for label in ("Run native smoke tests", "Test standalone compiler without development tools on PATH"):
                        smoke_step = next(s for s in steps if s.startswith("name: " + label + "\n"))
                        self.assertIn("timeout-minutes: 6", smoke_step)

    def test_only_main_can_write_or_enter_writer_concurrency_group(self):
        for system in ("ci", "macos", "windows"):
            source = (ROOT / f".github/workflows/{system}.yml").read_text()
            if system == "ci":
                condition = "github.ref == 'refs/heads/main' && (github.event_name != 'workflow_dispatch' || inputs.restore-cache)"
            else:
                condition = "github.ref == 'refs/heads/main' && toJSON(inputs.restore-cache) != 'false' && !inputs.cache-read-only"
            self.assertIn(f"CACHE_WRITE: ${{{{ {condition} }}}}", source)
            self.assertIn(f"({condition}) && 'writer' || github.run_id", source)
            for step in re.split(r"(?m)^      - ", source)[1:]:
                if step.startswith("name: Run Linux verification with phase timings"):
                    self.assertNotIn("continue-on-error:", step)
                if "ci-cache.py prepare-save" in step or "uses: actions/cache/save@" in step:
                    self.assertIn("if: success() && env.CACHE_WRITE == 'true'", step)
                if "ci-cache.py prepare-save" in step:
                    self.assertIn("timeout-minutes: 4" if system == "windows" else "timeout-minutes: 2", step)
                if "ci-cache.py maintain" in step:
                    self.assertIn("if: always()", step)
                    self.assertIn("CACHE_WRITE", step)
                    self.assertIn("success", step)


class ReleaseWorkflowTest(unittest.TestCase):
    def test_release_waits_for_all_platforms_and_rolls_back_on_failure(self):
        source = (ROOT / ".github/workflows/release.yml").read_text()
        for system in ("macos", "windows"):
            with self.subTest(system=system):
                native = (ROOT / f".github/workflows/{system}.yml").read_text()
                self.assertIn("  workflow_call:\n    inputs:", native)
                job = source.split(f"  {system}:\n", 1)[1].split("\n\n", 1)[0]
                self.assertIn("needs: version", job)
                self.assertIn(f"uses: ./.github/workflows/{system}.yml", job)
                self.assertIn("    with:\n      cache-read-only: true", job)
                self.assertIn("actions: write", job)
        publish = source.split("  publish:\n", 1)[1].split("  rollback:\n", 1)[0]
        self.assertIn("needs: [build, macos, windows]", publish)
        rollback = source.split("  rollback:\n", 1)[1]
        self.assertIn("needs: [version, build, macos, windows, publish]", rollback)
        self.assertIn("if: github.event.deleted == false && failure()", rollback)
        self.assertIn("contents: write", rollback)


class ReleaseRollbackTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="xbn-release-rollback-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.repo = self.root / "source"
        self.remote = self.root / "owner" / "repo.git"
        self.remote.parent.mkdir()
        self.env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
                        GIT_TERMINAL_PROMPT="0")
        self.git("init", "--bare", "-q", str(self.remote))
        self.git("init", "-q", str(self.repo))
        self.git("-C", str(self.repo), "-c", "user.name=Test", "-c", "user.email=test@example.com",
                 "commit", "--allow-empty", "-qm", "release")
        self.commit = self.git("-C", str(self.repo), "rev-parse", "HEAD")
        self.ref = "refs/tags/v0.1.2"
        self.git("-C", str(self.repo), "-c", "user.name=Test", "-c", "user.email=test@example.com",
                 "tag", "-a", "v0.1.2", "-m", "release")
        self.git("-C", str(self.repo), "tag", "v0.1.3")
        self.git("-C", str(self.repo), "push", str(self.remote), self.ref, "refs/tags/v0.1.3")
        self.tag_oid = self.remote_oid(self.ref)
        source = (ROOT / ".github/workflows/release.yml").read_text()
        self.script = textwrap.dedent(source.split("  rollback:\n", 1)[1].split("        run: |\n", 1)[1])
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        gh = bin_dir / "gh"
        gh.write_text("#!/bin/sh\nset -eu\n"
                      'test "$1" = api\n'
                      'if [ "$2" = "repos/$GITHUB_REPOSITORY/immutable-releases" ]; then\n'
                      '  test "$3" = --jq && test "$4" = ".enabled == true" || exit 2\n'
                      '  test "$POLICY_FAILURE" = 0\n'
                      '  printf "%s\\n" "$IMMUTABLE"\n'
                      '  exit 0\n'
                      'fi\n'
                      'test "$2" = --paginate && test "$3" = "repos/$GITHUB_REPOSITORY/releases?per_page=100" || exit 2\n'
                      'test "$4" = --jq && test "$5" = ".[].tag_name" || exit 2\n'
                      'if [ -n "$REPLACEMENT_OID" ]; then\n'
                      '  git --git-dir="$REMOTE_DIR" update-ref "$GITHUB_REF" "$REPLACEMENT_OID"\n'
                      'fi\n'
                      'test "$API_FAILURE" = 0\n'
                      'printf "%s\\n" "$RELEASE_TAGS"\n')
        gh.chmod(0o755)
        self.env.update(PATH=f"{bin_dir}:{self.env['PATH']}",
                        GITHUB_SERVER_URL=self.root.as_uri(), GITHUB_REPOSITORY="owner/repo",
                        GITHUB_REF=self.ref, GITHUB_REF_NAME="v0.1.2", PUSHED_SHA=self.tag_oid,
                        RUNNER_TEMP=str(self.root), REMOTE_DIR=str(self.remote),
                        REPLACEMENT_OID="", POLICY_FAILURE="0", IMMUTABLE="true", API_FAILURE="0", RELEASE_TAGS="")

    def git(self, *args):
        return subprocess.run(["git", *args], env=self.env, check=True, text=True,
                              capture_output=True).stdout.strip()

    def remote_oid(self, ref):
        refs = self.git("ls-remote", "--refs", str(self.remote), ref)
        return refs.split()[0] if refs else None

    def rollback(self, **overrides):
        return subprocess.run(["bash", "-c", self.script], env=dict(self.env, **overrides),
                              cwd=self.root, text=True, capture_output=True)

    def test_deletes_failed_annotated_tag_for_raw_or_peeled_oid(self):
        for oid in (self.tag_oid, self.commit):
            with self.subTest(oid=oid):
                result = self.rollback(PUSHED_SHA=oid)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIsNone(self.remote_oid(self.ref))
                self.assertEqual(self.remote_oid("refs/tags/v0.1.3"), self.commit)
                self.git("-C", str(self.repo), "push", str(self.remote), self.ref)

    def test_deletes_failed_lightweight_tag(self):
        ref = "refs/tags/v0.1.3"
        result = self.rollback(GITHUB_REF=ref, GITHUB_REF_NAME="v0.1.3", PUSHED_SHA=self.commit)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIsNone(self.remote_oid(ref))
        self.assertEqual(self.remote_oid(self.ref), self.tag_oid)

    def test_already_deleted_tag_is_success(self):
        self.git("-C", str(self.repo), "push", str(self.remote), f":{self.ref}")
        result = self.rollback()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIsNone(self.remote_oid(self.ref))

    def test_unconfirmed_immutability_keeps_unpublished_tag(self):
        for args in ({"IMMUTABLE": "false"}, {"IMMUTABLE": ""}, {"POLICY_FAILURE": "1"}):
            with self.subTest(args=args):
                result = self.rollback(**args)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("kept for manual review", result.stdout)
                self.assertEqual(self.remote_oid(self.ref), self.tag_oid)

    def test_existing_release_or_draft_keeps_tag(self):
        result = self.rollback(RELEASE_TAGS="v0.1.1\nv0.1.2")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.remote_oid(self.ref), self.tag_oid)

    def test_changed_tag_kept(self):
        self.git("--git-dir", str(self.remote), "update-ref", self.ref, self.commit)
        result = self.rollback()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.remote_oid(self.ref), self.commit)

    def test_tag_changed_after_lookup_is_protected_by_lease(self):
        result = self.rollback(REPLACEMENT_OID=self.commit)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.remote_oid(self.ref), self.commit)

    def test_release_list_failure_keeps_tag(self):
        result = self.rollback(API_FAILURE="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.remote_oid(self.ref), self.tag_oid)

    def test_missing_pushed_sha_keeps_lightweight_tag(self):
        ref = "refs/tags/v0.1.3"
        result = self.rollback(GITHUB_REF=ref, GITHUB_REF_NAME="v0.1.3", PUSHED_SHA="")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.remote_oid(ref), self.commit)

    def test_non_release_ref_is_rejected(self):
        result = self.rollback(GITHUB_REF="refs/heads/main", GITHUB_REF_NAME="main")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Unexpected release ref", result.stderr)
        self.assertEqual(self.remote_oid(self.ref), self.tag_oid)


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

    def test_linux_prepare_copies_sdk_and_thread_safety_reference(self):
        # Use the real preparation function with an isolated checkout and workdir.
        # Simulate the container architecture; do not require Docker on other CI.
        source = self.root / "source"
        work = self.root / "work"
        work.mkdir()
        for name in (".github", "crates", "examples", "scripts", "tests", "docs"):
            (source / name).mkdir(parents=True)
        for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "compose.yaml"):
            (source / name).touch()
        reference = Path("docs/XBN-THREAD-SAFETY-REFERENCE.md")
        sdk_manifests = (Path("tools/xbn-sdk/Cargo.toml"), Path("tools/xbn-sdk/publisher/Cargo.toml"))
        for manifest in sdk_manifests:
            (source / manifest).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / manifest, source / manifest)
        (source / "tools/xbn-mcp").mkdir()
        (source / "tools/xbn-mcp/Cargo.toml").touch()
        shutil.copyfile(ROOT / reference, source / reference)
        shutil.copyfile(ROOT / "scripts/ci-timing.sh", source / "scripts/ci-timing.sh")
        script = source / "scripts/test-linux.sh"
        script.write_text((ROOT / "scripts/test-linux.sh").read_text()
                          .replace("/source/", f"{source}/"))
        self.executable("uname", "printf 'Linux aarch64\n'\n")
        self.executable("rustc", "printf 'rustc test\n'\n")
        env = dict(self.env, XBN_TEST_ARCH="arm64")
        result = subprocess.run(["/bin/sh", str(script), "prepare"], cwd=work,
                                env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((work / reference).read_bytes(), (source / reference).read_bytes())
        for manifest in sdk_manifests:
            self.assertEqual((work / manifest).read_bytes(), (source / manifest).read_bytes())
        self.assertFalse((work / "tools/xbn-mcp").exists())
        # Changes to a compile-time test input must trigger Linux CI by themselves.
        workflow = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertEqual(workflow.count(f"      - '{reference.as_posix()}'\n"), 2)
        self.assertEqual(workflow.count("      - 'tools/xbn-sdk/**'\n"), 2)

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
