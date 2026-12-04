#!/usr/bin/env python3
"""Check local build preparation without installing tools or compiling XBN."""

import contextlib
import importlib.util
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("build_local", ROOT / "scripts/build-local.py")
BUILD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BUILD)


class LocalBuildTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="xbn local build ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        shutil.copyfile(ROOT / "rust-toolchain.toml", self.root / "rust-toolchain.toml")
        self.channel = BUILD.tomllib.loads((self.root / "rust-toolchain.toml").read_text())["toolchain"]["channel"]

    def toolchain(self, host, command, env):
        if command == ["rustc", "--version"]:
            return f"rustc {self.channel} (test)"
        if command == ["rustc", "-vV"]:
            return f"rustc {self.channel}\nhost: {host}"
        self.fail(f"Unexpected command: {command}")

    def test_each_platform_builds_with_prepared_environment_and_reports_output(self):
        for system, machine, host, builder, binary in (
            ("darwin", "arm64", "aarch64-apple-darwin", "build-macos-standalone.sh", "xbn"),
            ("win32", "AMD64", "x86_64-pc-windows-msvc", "build-windows-standalone.py", "xbn.exe"),
        ):
            with self.subTest(system=system):
                target = self.root / f"output with spaces {system}"
                output = target / "standalone" / binary
                def prepare(env):
                    env["PATH"] = "prepared tool paths"
                def build(command, **kwargs):
                    self.assertEqual(Path(command[-1]), self.root / "scripts" / builder)
                    self.assertEqual(kwargs["cwd"], self.root)
                    self.assertEqual(kwargs["env"]["PATH"], "prepared tool paths")
                    self.assertTrue(kwargs["check"])
                    output.parent.mkdir(parents=True)
                    output.touch()
                stdout = io.StringIO()
                with patch.object(BUILD, "ROOT", self.root), patch.object(BUILD.sys, "platform", system), \
                        patch.object(BUILD.platform, "machine", return_value=machine), \
                        patch.object(BUILD, "require_tool"), \
                        patch.object(BUILD, "capture", side_effect=lambda c, e: self.toolchain(host, c, e)), \
                        patch.object(BUILD, "prepare_macos", side_effect=prepare), \
                        patch.object(BUILD, "prepare_windows", side_effect=prepare), \
                        patch.dict(os.environ, CARGO_TARGET_DIR=str(target)), \
                        patch.object(BUILD.subprocess, "run", side_effect=build), contextlib.redirect_stdout(stdout):
                    BUILD.main()
                self.assertIn(str(output), stdout.getvalue())

    def test_unsupported_platforms_stop_before_running_tools(self):
        for system, machine in (("darwin", "x86_64"), ("linux", "aarch64"), ("win32", "ARM64")):
            with self.subTest(system=system, machine=machine), patch.object(BUILD.sys, "platform", system), \
                    patch.object(BUILD.platform, "machine", return_value=machine), \
                    patch.object(BUILD.subprocess, "run") as run, patch.object(BUILD, "capture") as capture:
                with self.assertRaisesRegex(RuntimeError, "Unsupported platform"):
                    BUILD.main()
                run.assert_not_called()
                capture.assert_not_called()

    def test_wrong_rust_version_and_host_stop_before_building(self):
        for responses, message in ((["rustc 1.0.0 (wrong)"], "Use Rust"),
                                   ([f"rustc {self.channel}", "host: x86_64-apple-darwin"], "host toolchain")):
            with self.subTest(message=message), patch.object(BUILD, "ROOT", self.root), \
                    patch.object(BUILD.sys, "platform", "darwin"), \
                    patch.object(BUILD.platform, "machine", return_value="arm64"), \
                    patch.object(BUILD, "require_tool"), patch.object(BUILD, "capture", side_effect=responses), \
                    patch.object(BUILD, "prepare_macos") as prepare:
                with self.assertRaisesRegex(RuntimeError, message):
                    BUILD.main()
                prepare.assert_not_called()

    def test_failed_build_is_propagated_and_never_reported_as_success(self):
        output = io.StringIO()
        failure = subprocess.CalledProcessError(23, ["builder"])
        with patch.object(BUILD, "ROOT", self.root), patch.object(BUILD.sys, "platform", "darwin"), \
                patch.object(BUILD.platform, "machine", return_value="arm64"), \
                patch.object(BUILD, "require_tool"), patch.object(BUILD, "prepare_macos"), \
                patch.object(BUILD, "capture", side_effect=lambda c, e: self.toolchain("aarch64-apple-darwin", c, e)), \
                patch.object(BUILD.subprocess, "run", side_effect=failure), contextlib.redirect_stdout(output):
            with self.assertRaises(subprocess.CalledProcessError) as error:
                BUILD.main()
        self.assertEqual(error.exception.returncode, 23)
        self.assertEqual(output.getvalue(), "")

    def test_missing_tools_include_the_remedy(self):
        with patch.object(BUILD.shutil, "which", return_value=None):
            with self.assertRaisesRegex(RuntimeError, "Missing rustc.*Install Rust"):
                BUILD.require_tool("rustc", "Install Rust", {"PATH": ""})

    def windows_environment(self, installed=True):
        directory = self.root / "MSYS2 with spaces"
        binaries = directory / "ucrt64/bin"
        binaries.mkdir(parents=True)
        for name in ("gcc.exe", "ar.exe", "objdump.exe", "ld.lld.exe"):
            (binaries / name).touch()
        libraries = self.root / "target libraries"
        libraries.mkdir()
        if installed:
            (libraries / "libstd-example.rlib").touch()
        env = {"MSYS_ROOT": str(directory), "PATH": "original"}
        def capture(command, env):
            if command[-1] == "-dumpmachine":
                return "x86_64-w64-mingw32"
            if "target-libdir" in command:
                return str(libraries)
            self.fail(f"Unexpected command: {command}")
        return env, binaries, capture

    def test_windows_finds_msys_and_does_not_install_an_existing_target(self):
        env, binaries, capture = self.windows_environment()
        with patch.object(BUILD, "capture", side_effect=capture), patch.object(BUILD.subprocess, "run") as run:
            BUILD.prepare_windows(env)
        self.assertEqual(env["PATH"], str(binaries) + os.pathsep + "original")
        self.assertEqual(run.call_count, 1)
        self.assertIn("xbn_toolchain_probe", run.call_args.args[0])

    def test_windows_installs_missing_target_and_stops_if_installation_fails(self):
        env, _, capture = self.windows_environment(installed=False)
        with patch.object(BUILD, "capture", side_effect=capture), \
                patch.object(BUILD, "require_tool", return_value="rustup"), \
                patch.object(BUILD.subprocess, "run") as run:
            BUILD.prepare_windows(env)
            self.assertEqual(run.call_args_list[0].args[0], ["rustup", "target", "add", "x86_64-pc-windows-gnu"])
            self.assertEqual(run.call_count, 2)
            run.reset_mock(side_effect=True)
            run.side_effect = subprocess.CalledProcessError(9, ["rustup"])
            with self.assertRaises(subprocess.CalledProcessError):
                BUILD.prepare_windows(env)
            self.assertEqual(run.call_count, 1)

    def test_windows_reports_missing_sdk_and_does_not_start_a_build(self):
        env, _, capture = self.windows_environment()
        with patch.object(BUILD, "capture", side_effect=capture), \
                patch.object(BUILD.subprocess, "run", side_effect=subprocess.CalledProcessError(1, ["rustc"])):
            with self.assertRaisesRegex(RuntimeError, "Visual Studio Build Tools.*Windows SDK"):
                BUILD.prepare_windows(env)

    def test_windows_reports_missing_mingw_tools(self):
        with patch.object(BUILD.shutil, "which", return_value=None), patch.object(BUILD.Path, "is_file", return_value=False):
            with self.assertRaisesRegex(RuntimeError, "mingw-w64-ucrt-x86_64-lld.*MSYS_ROOT"):
                BUILD.prepare_windows({"PATH": ""})

    def test_macos_reports_missing_bundled_linker_before_building(self):
        with patch.object(BUILD, "require_tool", side_effect=lambda name, instructions, env: name), \
                patch.object(BUILD, "capture", side_effect=[str(self.root), "clang", str(self.root)]):
            with self.assertRaisesRegex(RuntimeError, "rust-lld.*Reinstall"):
                BUILD.prepare_macos({"PATH": ""})

    @unittest.skipIf(os.name == "nt", "POSIX shell stub")
    def test_macos_lower_level_builder_also_rejects_intel(self):
        binaries = self.root / "bin"
        binaries.mkdir()
        uname = binaries / "uname"
        uname.write_text('#!/bin/sh\ncase "$1" in -s) echo Darwin;; -m) echo x86_64;; esac\n')
        uname.chmod(0o755)
        result = subprocess.run(["/bin/sh", ROOT / "scripts/build-macos-standalone.sh"],
                                env={**os.environ, "PATH": str(binaries) + os.pathsep + os.environ["PATH"]},
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Intel Macs are not supported", result.stderr)


if __name__ == "__main__":
    unittest.main()
