#!/usr/bin/env python3
"""Verify Cargo rebuilds changed sources and bundle inputs after cache restore."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class RestoredCargoBuildTest(unittest.TestCase):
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
