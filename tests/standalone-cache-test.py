#!/usr/bin/env python3
"""Verify Cargo rebuilds changed sources and bundle inputs after cache restore."""

import json
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]


def load_script(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / "scripts" / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


CACHED = load_script("build-cached-windows")
BUNDLE = load_script("build-windows-standalone")


class RestoredCargoBuildTest(unittest.TestCase):
    def test_cached_wrapper_runs_current_local_script_and_syncs_tracked_files(self):
        with tempfile.TemporaryDirectory(prefix="xbn cached wrapper 日本語 ") as directory:
            root = Path(directory)
            checkout = root / "checkout"
            (checkout / "scripts").mkdir(parents=True)
            builder = checkout / "scripts/build-local.py"
            builder.write_text('from pathlib import Path\nimport os\n'
                               'assert Path.cwd() == Path(__file__).resolve().parents[1]\n'
                               '(Path(os.environ["CARGO_TARGET_DIR"]) / "invoked").write_text('
                               'Path("input.txt").read_text())\n', encoding="utf-8")
            (checkout / "input.txt").write_text("current input", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=checkout, capture_output=True, check=True, timeout=30)
            subprocess.run(["git", "add", "."], cwd=checkout, capture_output=True, check=True, timeout=30)
            (checkout / "untracked.txt").write_text("not a CI input", encoding="utf-8")
            target = root / "cache"
            with patch.object(CACHED, "ROOT", checkout), patch.dict(os.environ, CARGO_TARGET_DIR=str(target)):
                CACHED.main()
                self.assertEqual((target / "invoked").read_text(), "current input")
                self.assertFalse((target / "source/untracked.txt").exists())
                added = checkout / "new-module.rs"
                added.write_text("new tracked input", encoding="utf-8")
                subprocess.run(["git", "add", added.name], cwd=checkout, capture_output=True, check=True, timeout=30)
                CACHED.main()
                self.assertEqual((target / "source/new-module.rs").read_text(), "new tracked input")
                added.unlink()
                CACHED.main()
                self.assertFalse((target / "source/new-module.rs").exists())
                builder.write_text("raise SystemExit(7)\n", encoding="utf-8")
                with self.assertRaises(subprocess.CalledProcessError) as error:
                    CACHED.main()
                self.assertEqual(error.exception.returncode, 7)
            with patch.object(CACHED, "ROOT", checkout), patch.dict(os.environ, CARGO_TARGET_DIR=str(checkout)):
                with self.assertRaisesRegex(ValueError, "must not contain"):
                    CACHED.main()

    def test_cached_sources_and_payload_survive_fresh_checkout_without_hiding_changes(self):
        with tempfile.TemporaryDirectory(prefix="xbn cached inputs 日本語 ") as directory:
            root = Path(directory)
            project = root / "checkout"
            project.mkdir()
            (project / "src").mkdir()
            shutil.copyfile(ROOT / "rust-toolchain.toml", project / "rust-toolchain.toml")
            (project / "Cargo.toml").write_text(
                '[package]\nname = "cache-input-probe"\nversion = "0.0.0"\nedition = "2024"\n', encoding="utf-8")
            (project / "build.rs").write_text(
                'fn main() { println!("cargo::rerun-if-env-changed=XBN_WINDOWS_BUNDLE"); }\n', encoding="utf-8")
            source = project / "src/main.rs"
            source.write_text('include!(env!("XBN_WINDOWS_BUNDLE"));\nmod version;\n'
                              'fn main() { print!("{}:{}:{}", version::TEXT, FILES[0].1[0], LINK_INPUTS[0]); }\n',
                              encoding="utf-8")
            (project / "src/version.rs").write_text('pub const TEXT: &str = "source-v1";\n', encoding="utf-8")
            target = root / "cached target"
            staged = target / "source"
            inputs = target / "standalone-inputs"
            env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0")
            # This test explicitly changes RUSTFLAGS later.
            env.pop("CARGO_ENCODED_RUSTFLAGS", None)
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=project, env=env,
                           capture_output=True, check=True, timeout=60)
            git_env = dict(os.environ, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
            def git(*args, cwd=project):
                subprocess.run(["git", *args], cwd=cwd, env=git_env, capture_output=True, check=True, timeout=30)
            git("init", "-q")
            git("config", "core.autocrlf", "false")
            git("add", ".")
            git("-c", "user.name=Cache Test", "-c", "user.email=cache@example.invalid", "commit", "-qm", "fixture")
            host = subprocess.check_output(["rustc", "-vV"], text=True)
            host = next(line.removeprefix("host: ") for line in host.splitlines() if line.startswith("host: "))
            executable = target / host / "release" / ("cache-input-probe.exe" if os.name == "nt" else "cache-input-probe")
            payload = root / "toolchain payload"
            payload.write_bytes(b"A")

            def prepare(checkout, sequence="program.obj"):
                CACHED.sync_sources(checkout, staged)
                env["XBN_WINDOWS_BUNDLE"] = str(BUNDLE.bundle_manifest(
                    {"payload.bin": payload}, [sequence], inputs))

            def build(expected):
                result = subprocess.run(["cargo", "build", "--locked", "--offline", "--release", "--target", host,
                                         "--message-format=json"], cwd=staged, env=env, capture_output=True,
                                        encoding="utf-8", timeout=120)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(subprocess.check_output([str(executable)], text=True, timeout=30), expected)
                artifacts = [m for m in map(json.loads, result.stdout.splitlines())
                             if m.get("reason") == "compiler-artifact" and "bin" in m["target"]["kind"]]
                return artifacts[-1]["fresh"]

            def snapshot(name):
                saved = root / name
                # The exact directories cached by Windows CI, including persistent inputs.
                for relative in (Path("release"), Path(host) / "release", Path("source"), Path("standalone-inputs")):
                    shutil.copytree(target / relative, saved / relative)
                return saved

            def restore(saved):
                shutil.rmtree(target)
                shutil.copytree(saved, target)

            prepare(project)
            self.assertFalse(build("source-v1:65:program.obj"))
            self.assertTrue(build("source-v1:65:program.obj"))
            saved = snapshot("initial cache")
            checkout = root / "fresh checkout"
            git("-c", "core.autocrlf=false", "clone", "--quiet", "--no-hardlinks", str(project), str(checkout))
            payload.write_bytes(b"A")  # Same toolchain bytes, new checkout/install timestamps.
            restore(saved)
            source_time = (staged / "src/version.rs").stat().st_mtime_ns
            payload_time = (inputs / "payload.bin").stat().st_mtime_ns
            prepare(checkout)
            self.assertEqual((staged / "src/version.rs").stat().st_mtime_ns, source_time)
            self.assertEqual((inputs / "payload.bin").stat().st_mtime_ns, payload_time)
            self.assertTrue(build("source-v1:65:program.obj"))

            version = checkout / "src/version.rs"
            original_time = version.stat().st_mtime_ns
            version.write_text('pub const TEXT: &str = "source-v2";\n', encoding="utf-8")
            os.utime(version, ns=(original_time, original_time))
            prepare(checkout)
            self.assertFalse(build("source-v2:65:program.obj"))
            saved = snapshot("changed source cache")
            payload_time = payload.stat().st_mtime_ns
            payload.write_bytes(b"B")
            os.utime(payload, ns=(payload_time, payload_time))
            restore(saved)
            prepare(checkout)
            self.assertFalse(build("source-v2:66:program.obj"))
            prepare(checkout, sequence="changed.obj")
            self.assertFalse(build("source-v2:66:changed.obj"))
            self.assertTrue(build("source-v2:66:changed.obj"))
            env["RUSTFLAGS"] = "-Copt-level=1"
            self.assertFalse(build("source-v2:66:changed.obj"))

            # Deleted tracked modules must disappear from the cached sources too.
            version.unlink()
            prepare(checkout)
            self.assertFalse((staged / "src/version.rs").exists())
            result = subprocess.run(["cargo", "build", "--locked", "--offline", "--release", "--target", host],
                                    cwd=staged, env=env, capture_output=True, text=True, timeout=120)
            self.assertNotEqual(result.returncode, 0, "Deleted module incorrectly reused a cached binary")
            self.assertIn("version", result.stderr)

    def test_cold_restore_bundle_replacement_and_source_change(self):
        with tempfile.TemporaryDirectory(prefix="xbn restored Cargo 日本語 ") as directory:
            root = Path(directory)
            project = root / "project"
            project.mkdir()
            shutil.copyfile(Path(__file__).resolve().parents[1] / "rust-toolchain.toml", project / "rust-toolchain.toml")
            (project / "Cargo.toml").write_text(
                '[package]\nname = "cache-probe"\nversion = "0.0.0"\nedition = "2024"\n', encoding="utf-8")
            (project / "build.rs").write_text(
                'fn main() { println!("cargo::rerun-if-env-changed=XBN_WINDOWS_BUNDLE"); }\n', encoding="utf-8")
            (project / "src").mkdir()
            source = project / "src/main.rs"
            source.write_text('include!(env!("XBN_WINDOWS_BUNDLE"));\n'
                              'fn main() { print!("source-v1:{PAYLOAD}"); }\n', encoding="utf-8")
            target = root / "standalone target"
            env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0")
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=project, env=env,
                           capture_output=True, check=True, timeout=60)
            host = subprocess.check_output(["rustc", "-vV"], text=True)
            host = next(line.removeprefix("host: ") for line in host.splitlines() if line.startswith("host: "))
            executable = target / host / "release" / ("cache-probe.exe" if os.name == "nt" else "cache-probe")

            def bundle(name, contents):
                temporary = root / name
                temporary.mkdir()
                payload = temporary / "payload.txt"
                payload.write_text(contents, encoding="utf-8")
                manifest = temporary / "bundle.rs"
                manifest.write_text('const PAYLOAD: &str = include_str!(' +
                                    json.dumps(payload.as_posix(), ensure_ascii=False) + ');\n', encoding="utf-8")
                env["XBN_WINDOWS_BUNDLE"] = str(manifest)

            def build(expected):
                result = subprocess.run(["cargo", "build", "--locked", "--offline", "--release",
                                         "--target", host, "--message-format=json"],
                                        cwd=project, env=env, capture_output=True, encoding="utf-8", timeout=120)
                self.assertEqual(result.returncode, 0, result.stderr)
                output = subprocess.check_output([str(executable)], text=True, timeout=30)
                self.assertEqual(output, expected)
                artifacts = [message for message in map(json.loads, result.stdout.splitlines())
                             if message.get("reason") == "compiler-artifact"
                             and "bin" in message.get("target", {}).get("kind", [])]
                return artifacts[-1]["fresh"]

            def snapshot(name):
                saved = root / name
                saved.mkdir()
                # Match the CI cache: host build dependencies plus target release outputs.
                for relative in (Path("release"), Path(host) / "release"):
                    shutil.copytree(target / relative, saved / relative)
                return saved

            def restore(saved):
                shutil.rmtree(target)
                shutil.copytree(saved, target)

            bundle("first temporary bundle", "payload-v1")
            self.assertFalse(build("source-v1:payload-v1"))
            saved = snapshot("first cache")
            restore(saved)
            self.assertTrue(build("source-v1:payload-v1"))

            # The packaging script removes its old temporary manifest and creates a new one.
            shutil.rmtree(root / "first temporary bundle")
            bundle("new temporary bundle", "payload-v2")
            restore(saved)
            self.assertFalse(build("source-v1:payload-v2"))
            saved = snapshot("updated cache")
            source.write_text(source.read_text().replace("source-v1", "source-v2"), encoding="utf-8")
            restore(saved)
            self.assertFalse(build("source-v2:payload-v2"))


if __name__ == "__main__":
    unittest.main()
