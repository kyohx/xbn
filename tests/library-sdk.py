#!/usr/bin/env python3
"""Exercise two independently published native libraries with one XBN executable."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/fixtures/library-sdk"


def run(*args, **kw):
    return subprocess.run(args, text=True, check=True, **kw)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("xbn", type=lambda p: Path(p).resolve())
    cli.add_argument("packer", type=lambda p: Path(p).resolve())
    cli.add_argument("target", help="XBN executable output triple, runnable on this host")
    cli.add_argument("--no-tools", action="store_true", help="test distribution compiler with an empty PATH")
    args = cli.parse_args()
    with tempfile.TemporaryDirectory(prefix="xbn-native-sdk-") as base:
        base = Path(base)
        app = base / "client"
        libs = app / "lib"
        libs.mkdir(parents=True)
        author = base / "author"
        author.mkdir()
        meta = author / "metadata"
        sdk = ROOT / "crates/library-sdk"
        cargo_target = Path(os.environ.get("CARGO_TARGET_DIR", base / "target")).resolve()
        author_env = {**os.environ, "XBN_SDK_METADATA_DIR": str(meta), "CARGO_TARGET_DIR": str(cargo_target)}
        packages = {}
        for module in ("words", "counts"):
            crate = author / module
            shutil.copytree(FIXTURE / module, crate, ignore=shutil.ignore_patterns("target", "Cargo.lock"))
            manifest = crate / "Cargo.toml"
            # Serialize paths as TOML basic strings (including Windows backslashes).
            manifest.write_text(manifest.read_text().replace('"../../../../crates/library-sdk"', json.dumps(str(sdk))))
            shutil.copy(ROOT / "Cargo.lock", crate / "Cargo.lock")
            run("cargo", "build", "--release", "--target", args.target, "--manifest-path", manifest, env=author_env)
            # The Windows GNU staticlib uses .a; MSVC names archives .lib.
            filename = f"fixture_{module}.lib" if args.target.endswith("-msvc") else f"libfixture_{module}.a"
            archive = cargo_target / args.target / "release" / filename
            target_arg = f"{args.target}={archive}"
            packages[module] = libs / f"{module}.xbn.lib"
            run(args.packer, module, "0.1.0", meta / f"{module}.api.json", packages[module], target_arg)
            if module == "words":
                # Same names/arity, different concurrency contract. Symbol checks
                # alone must not let inconsistent public metadata through.
                bad = json.loads((meta / "words.api.json").read_bytes())
                bad["functions"][0]["thread_safe"] = False
                (meta / "bad.json").write_text(json.dumps(bad))
                failed = subprocess.run([args.packer, module, "0.1.0", meta / "bad.json", libs / "bad.xbn.lib", target_arg],
                                        text=True, capture_output=True)
                assert failed.returncode and "signature" in failed.stderr, failed
        shutil.rmtree(author)  # Consumer builds after the publisher source/metadata disappear.
        (app / "xbn.toml").write_text('[dependencies]\nwords = "lib/words.xbn.lib"\ncounts = "lib/counts.xbn.lib"\n')
        shutil.copy(FIXTURE / "main.xbn", app)
        (app / "test_native.xbn").write_text("""import test
import words
import counts
func test_sdk()
    test.assert_equal(words.decorate("ok"), "[ok]")
    test.assert_equal(counts.startup_count(), 1)
endfunc
""")
        expected = (FIXTURE / "expected.txt").read_text()
        consume = dict(env=os.environ.copy(), cwd=app)
        if args.no_tools:
            empty = base / "empty-path"
            empty.mkdir()
            consume["env"]["PATH"] = str(empty)
        # Late mix-up (after packing): use a valid ZIP and an unchanged native
        # archive. Names/arity and target still match, but the return type does
        # not. The consumer must reject it at check time, before any call.
        original = base / "original-words.lib"
        packages["words"].rename(original)
        with zipfile.ZipFile(original) as src, zipfile.ZipFile(packages["words"], "w") as dest:
            for member in src.namelist():
                data = src.read(member)
                if member == "api.json":
                    api = json.loads(data)
                    fn = next(f for f in api["functions"] if f["name"] == "decorate")
                    fn["result"] = "int"
                    data = json.dumps(api).encode()
                dest.writestr(member, data)
        rejected = subprocess.run([args.xbn, "check", "main.xbn"], text=True, capture_output=True, **consume)
        assert rejected.returncode and "signature" in rejected.stderr.lower(), rejected
        original.replace(packages["words"])
        run(args.xbn, "check", "main.xbn", **consume)
        assert run(args.xbn, "run", "main.xbn", capture_output=True, **consume).stdout == expected
        run(args.xbn, "test", "--quiet", "test_native.xbn", **consume)
        exe = app / ("app.exe" if os.name == "nt" else "app")
        run(args.xbn, "build", "main.xbn", "-o", exe, **consume)
        shutil.rmtree(libs)
        assert run(exe, capture_output=True, **consume).stdout == expected
    print("SDK: two native libraries, metadata, exceptions and standalone execution passed")


if __name__ == "__main__":
    main()
