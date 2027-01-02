#!/usr/bin/env python3
"""Exercise two independently published native libraries with one XBN executable."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/fixtures/library-sdk"


def run(*args, **kw):
    try:
        return subprocess.run(args, text=True, check=True, **kw)
    except subprocess.CalledProcessError as err:
        if err.stderr:
            print(err.stderr, file=sys.stderr)
        raise


def check_pack_destinations(packer, api, archive, target, tmp):
    """A republish may replace a package, never one of its source files."""
    tmp.mkdir()
    api = Path(shutil.copy(api, tmp))
    archive = Path(shutil.copy(archive, tmp))
    imports = tmp / "imports.json"
    imports.write_text("{}")
    args = ["--system-imports", imports, f"{target}={archive}"]
    # Use both absolute and relative names, including filesystem aliases.
    outputs = [api.name, archive, imports]
    alias = tmp / "hard-link"
    os.link(api, alias)
    outputs.append(alias)
    if os.name == "posix":
        alias = tmp / "symbolic-link"
        alias.symlink_to(imports)
        outputs.append(alias)
    for output in outputs:
        dest = tmp / output
        before = dest.read_bytes()
        result = subprocess.run([packer, "words", "0.1.0", api, output, *args],
                                cwd=tmp, capture_output=True, text=True)
        assert result.returncode and "output would replace input" in result.stderr, result
        assert dest.read_bytes() == before
    out = tmp / "words.xbn.lib"
    out.write_bytes(b"old package")
    run(packer, "words", "0.1.0", api, out, *args, cwd=tmp)
    assert zipfile.is_zipfile(out)


def check_metadata_mismatch(compiler, package, original, consume):
    """Valid, independently parseable metadata must match the linked archive."""
    package.rename(original)
    # Archive payloads are identical in all 16 malformed metadata cases. Read
    # them once; reload api.json from its original bytes for each mutation.
    with zipfile.ZipFile(original) as src:
        members = [(name, src.read(name)) for name in src.namelist()]
    for change in ("scalar result", "nested field", "complex result", "unknown ABI", "missing ABI",
                   "removed copy ABI", "native result", "unknown native ABI", "missing native ABI",
                   "method result", "method contract", "unknown method ABI", "missing method ABI",
                   "stream result", "unknown stream ABI", "missing stream ABI"):
        with zipfile.ZipFile(package, "w") as dest:
            for member, data in members:
                if member == "api.json":
                    api = json.loads(data)
                    if change == "scalar result":
                        fn = next(f for f in api["functions"] if f["name"] == "decorate")
                        fn["result"] = "int"
                    elif change == "nested field":
                        point = next(r for r in api["structs"] if r["name"] == "Point")
                        field = next(f for f in point["fields"] if f["name"] == "x")
                        field["type"] = "int"
                    elif change == "complex result":
                        fn = next(f for f in api["functions"] if f["name"] == "echo_ints")
                        fn["result"] = {"array": ["float", 1]}
                    elif change == "unknown ABI":
                        api["native_value_abi"] = "read_only_v999"
                    elif change == "removed copy ABI":
                        api["native_value_abi"] = "copy_v1"
                    elif change == "missing ABI":
                        del api["native_value_abi"]
                    elif change == "native result":
                        fn = next(f for f in api["functions"] if f["name"] == "new_counter")
                        fn["result"] = "Ticket"
                    elif change == "unknown native ABI":
                        api["native_ref_abi"] = "opaque_v999"
                    elif change == "missing native ABI":
                        del api["native_ref_abi"]
                    elif change == "method result":
                        owner = next(r for r in api["native_methods"] if r["name"] == "Counter")
                        method = next(f for f in owner["methods"] if f["name"] == "add")
                        method["result"] = "Ticket"
                    elif change == "method contract":
                        owner = next(r for r in api["native_methods"] if r["name"] == "Counter")
                        owner["implements"] = [c for c in owner["implements"] if c["name"] != "Closeable"]
                    elif change == "unknown method ABI":
                        api["native_method_abi"] = "methods_v999"
                    elif change == "missing method ABI":
                        del api["native_method_abi"]
                    elif change == "stream result":
                        fn = next(f for f in api["functions"] if f["name"] == "stream_ints")
                        fn["result"] = {"stream": "float"}
                    elif change == "unknown stream ABI":
                        api["native_stream_abi"] = "pull_v999"
                    else:
                        del api["native_stream_abi"]
                    data = json.dumps(api).encode()
                dest.writestr(member, data)
        rejected = subprocess.run([compiler, "check", "main.xbn"], text=True,
                                  capture_output=True, **consume)
        assert rejected.returncode and rejected.stderr, (change, rejected)
        if change in ("scalar result", "nested field", "complex result", "native result", "method result", "method contract", "stream result"):
            assert "signature" in rejected.stderr.lower(), (change, rejected)
        else:
            assert any(word in rejected.stderr.lower() for word in
                       ("signature", "abi", "native", "read_only_v999", "copy_v1", "opaque_v999", "methods_v999", "pull_v999", "unknown variant")), (change, rejected)
    original.replace(package)


def check_native_rejections(compiler, app, consume):
    """Opaque nominal types cannot be synthesized, serialized, or forged."""
    cases = {
        "construct": ("import words", "let value = words.Counter()"),
        "integer": ("import words", "let value = int(words.new_counter(1))"),
        "module": ("import words\nimport foreign", "words.counter_get(foreign.new_counter(2))"),
        "type": ("import words", "words.counter_get(words.new_ticket(3))"),
        "argument": ("import words", "words.counter_add(4, 5)"),
        "static-method": ("import words", "words.Counter.add(1)"),
        "foreign-method": ("import foreign", "foreign.new_counter(1).add(2)"),
        "wrong-method-argument": ("import words", "words.new_counter(1).use_other(words.new_ticket(2))"),
        "wrong-method-label": ("import words", "words.new_counter(1).add(value=2)"),
        "wrong-method-arity": ("import words", "words.new_counter(1).add()"),
        "wrong-chain": ("import words", "words.new_counter(1).value().add(2)"),
        "native-field": ("import words", "print(words.new_counter(1).resource)"),
        "closeable-nominal": ("import words", "is_closed(words.new_ticket(1))"),
        "context-nominal": ("import words", "with value = words.new_close_only()\n    print(0)\nendwith"),
        "stream-type": ("import words", "let value: stream[float] = words.stream_ints(0, 1, 0)"),
        "stream-argument": ("import words", "words.echo_ints(words.stream_ints(0, 1, 0))"),
        "stream-close": ("import words", "words.stream_ints(0, 1, 0).close()"),
        "stream-context": ("import words", "with value = words.stream_ints(0, 1, 0)\n    print(0)\nendwith"),
        "json-encode": ("import words\nimport json", "json.encode(words.new_counter(1))"),
        "json-decode": ("import words\nimport json", 'json.decode[words.Counter]("{}")'),
    }
    source = app / "invalid_ref.xbn"
    for name, (imports, statement) in cases.items():
        source.write_text(imports + "\nfunc main()\n    " + statement + "\nendfunc\n")
        rejected = subprocess.run([compiler, "check", source.name], capture_output=True,
                                  text=True, **consume)
        assert rejected.returncode and rejected.stderr, (name, rejected)
    # Crossing a second public library ABI with a native reference is not
    # supported in this issue. Local XBN variables/functions/containers can
    # still hold it (test_native.xbn exercises these paths).
    source.write_text("import words\npub func exported() -> words.Counter\n"
                      "    return words.new_counter(1)\nendfunc\n")
    rejected = subprocess.run([compiler, "build", "--emit=lib", source.name,
                               "-o", app / "invalid_ref.xbn.lib"], capture_output=True, text=True, **consume)
    assert rejected.returncode and rejected.stderr, ("re-export", rejected)
    source.unlink()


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
        shutil.copy(FIXTURE / "hooks.rs", author)
        meta = author / "metadata"
        sdk = ROOT / "tools/xbn-sdk"
        cargo_target = Path(os.environ.get("CARGO_TARGET_DIR", base / "target")).resolve()
        author_env = {**os.environ, "XBN_SDK_METADATA_DIR": str(meta), "CARGO_TARGET_DIR": str(cargo_target)}
        packages = {}
        for module in ("words", "counts", "foreign"):
            crate = author / module
            shutil.copytree(FIXTURE / module, crate, ignore=shutil.ignore_patterns("target", "Cargo.lock"))
            manifest = crate / "Cargo.toml"
            # Serialize paths as TOML basic strings (including Windows backslashes).
            manifest.write_text(
                manifest.read_text()
                .replace('"../../../../tools/xbn-sdk"', json.dumps(str(sdk)))
                .replace('"../../../../tools/xbn-sdk/publisher"', json.dumps(str(sdk / "publisher")))
            )
            shutil.copy(ROOT / "Cargo.lock", crate / "Cargo.lock")
            run("cargo", "build", "--release", "--target", args.target, "--manifest-path", manifest, env=author_env)
            # The Windows GNU staticlib uses .a; MSVC names archives .lib.
            filename = f"fixture_{module}.lib" if args.target.endswith("-msvc") else f"libfixture_{module}.a"
            archive = cargo_target / args.target / "release" / filename
            target_arg = f"{args.target}={archive}"
            packages[module] = libs / f"{module}.xbn.lib"
            api = json.loads((meta / f"{module}.api.json").read_bytes())
            if module == "words":
                # All SDK extensions must coexist without changing existing exports.
                assert api.get("native_return_abi") == "record_v1", api
                assert api.get("native_value_abi") == "read_only_v1", api
                assert api.get("native_ref_abi") == "opaque_v1", api
                assert set(api.get("native_refs", ())) == {"Counter", "Ticket", "CloseOnly", "AliasCounter"}, api
                assert api.get("native_method_abi") == "methods_v1", api
                assert api.get("native_stream_abi") == "pull_v1", api
                functions = api["functions"] + [
                    method for owner in api["native_methods"] for method in owner["methods"]]
                stream_functions = [fn for fn in functions
                                    if isinstance(fn["result"], dict) and "stream" in fn["result"]]
                assert stream_functions and all(not fn.get("thread_safe", False)
                                                for fn in stream_functions), api
                assert {owner["name"] for owner in api.get("native_methods", ())} == {
                    "Counter", "Ticket", "CloseOnly", "AliasCounter"}, api
            else:
                assert "native_return_abi" not in api, api
                assert "native_value_abi" not in api, api
                assert "native_method_abi" not in api and "native_methods" not in api, api
                assert "native_stream_abi" not in api, api
                if module == "foreign":
                    assert api.get("native_ref_abi") == "opaque_v1", api
                    assert api.get("native_refs") == ["Counter"], api
                else:
                    assert "native_ref_abi" not in api and "native_refs" not in api, api
            run(args.packer, module, "0.1.0", meta / f"{module}.api.json", packages[module], target_arg)
            if module == "words":
                check_pack_destinations(args.packer, meta / "words.api.json", archive,
                                        args.target, base / "publish-inputs")
                # Same names/arity, different concurrency contract. Symbol checks
                # alone must not let inconsistent public metadata through.
                bad = json.loads((meta / "words.api.json").read_bytes())
                bad["functions"][0]["thread_safe"] = False
                (meta / "bad.json").write_text(json.dumps(bad))
                failed = subprocess.run([args.packer, module, "0.1.0", meta / "bad.json", libs / "bad.xbn.lib", target_arg],
                                        text=True, capture_output=True)
                assert failed.returncode and "signature" in failed.stderr, failed
                # One negative Rust compilation enforces the safe view API:
                # no mutation, escaping the callback lifetime, or sending it
                # to another thread via safe Rust.
                rejected = subprocess.run(
                    ["cargo", "check", "--release", "--target", args.target,
                     "--manifest-path", manifest, "--features", "read-only-negative"],
                    env=author_env, text=True, capture_output=True)
                assert rejected.returncode and "no method named `set`" in rejected.stderr, rejected
                assert "lifetime may not live long enough" in rejected.stderr, rejected
                assert ("cannot be sent between threads safely" in rejected.stderr
                        or "cannot be shared between threads safely" in rejected.stderr), rejected
                # The opaque reference itself has the same lifetime and
                # thread confinement, even for a Rust payload of just i64s.
                for name in ("cannot_keep_native", "requires_native_send", "requires_native_sync",
                             "requires_owned_send", "cannot_borrow_from_callback",
                             "cannot_keep_return", "requires_return_send", "requires_return_sync",
                             "requires_stream_send", "requires_stream_sync",
                             "cannot_capture_view", "cannot_capture_native"):
                    assert name in rejected.stderr, (name, rejected)
                assert "cannot move out of `value` because it is borrowed" in rejected.stderr, rejected
                # The doc-hidden SDK helpers which transfer raw owned words
                # must not provide a safe Rust allocation leak path.
                assert "E0133" in rejected.stderr, rejected
                for name in ("return_string", "return_bytes", "publish"):
                    assert any("call to unsafe function" in line and name in line
                               for line in rejected.stderr.splitlines()), (name, rejected)

        shutil.rmtree(author)  # Consumer builds after the publisher source/metadata disappear.
        (app / "xbn.toml").write_text('[dependencies]\nwords = "lib/words.xbn.lib"\ncounts = "lib/counts.xbn.lib"\nforeign = "lib/foreign.xbn.lib"\n')
        shutil.copy(FIXTURE / "main.xbn", app)
        shutil.copy(FIXTURE / "test_native.xbn", app)
        expected = (FIXTURE / "expected.txt").read_text()
        consume = dict(env=os.environ.copy(), cwd=app)
        if args.no_tools:
            empty = base / "empty-path"
            empty.mkdir()
            consume["env"]["PATH"] = str(empty)
            for key in ("XBN_RUNTIME", "LIB", "LIBPATH"):
                consume["env"].pop(key, None)
        # A stale field layout must be rejected before the first native call.
        started = time.monotonic()
        check_metadata_mismatch(args.xbn, packages["words"], base / "original-words.lib", consume)
        print(f"SDK metadata mismatch checks: {time.monotonic() - started:.3f}s", flush=True)
        started = time.monotonic()
        check_native_rejections(args.xbn, app, consume)
        print(f"SDK native reference rejection checks: {time.monotonic() - started:.3f}s", flush=True)
        run(args.xbn, "check", "main.xbn", **consume)
        assert run(args.xbn, "run", "main.xbn", capture_output=True, **consume).stdout == expected
        # Select public function/type names without introducing a qualifier.
        selected = app / "selected.xbn"
        selected.write_text((app / "main.xbn").read_text().replace(
            "import words\nimport counts",
            "import (words[*], counts[sum_values, startup_count, fail], words[decorate],)", 1
        ).replace("words.", "").replace("counts.", ""))
        run(args.xbn, "check", selected.name, **consume)
        assert run(args.xbn, "run", selected.name, capture_output=True, **consume).stdout == expected
        # Archive ownership validation must be independent of import order.
        reverse = app / "reverse.xbn"
        reverse.write_text((app / "main.xbn").read_text().replace(
            "import words\nimport counts", "import counts\nimport words", 1))
        run(args.xbn, "check", reverse.name, **consume)
        assert run(args.xbn, "run", reverse.name, capture_output=True, **consume).stdout == expected
        records = run(args.xbn, "test", "--quiet", "test_native.xbn", capture_output=True, **consume)
        assert "生存オブジェクト" not in records.stderr, records
        exe = app / ("app.exe" if os.name == "nt" else "app")
        run(args.xbn, "build", "main.xbn", "-o", exe, **consume)
        # Initialization includes both native libraries even if main never uses
        # their exports. Test the exact cleanup order, status, and primary error.
        # An earlier XBN module keeps a native owner across initialization
        # of counts; even an initialization failure must destroy it once.
        (app / "held.xbn").write_text("""import words[Counter, new_counter]
let retained = new_counter(123)
pub func retained_counter() -> Counter
    return retained
endfunc
""")
        lifetime = app / "lifetime.xbn"
        lifetime.write_text("""import (
    words[stream_ints],
    .held[retained_counter],
    counts[*],
    words[Counter],
    env,
    system,
)
func main()
    with manager = retained_counter()
        if manager.value() != 123 then
            throw Error("lost native owner")
        endif
        let mode = env.get("XBN_TEST_SDK_BODY") ?? ""
        for value in stream_ints(1234, 3, 0)
            if value != 1234 then
                throw Error("unexpected stream position")
            endif
            if mode == "error" then
                throw ValueError("body failed")
            elseif mode == "exit" then
                system.exit(7)
            endif
            break
        next
    endwith
endfunc
""")
        lifetime_exe = app / ("life.exe" if os.name == "nt" else "life")
        run(args.xbn, "build", lifetime, "-o", lifetime_exe, **consume)
        all_hooks = ["words.init", "counts.init", "counts.finish", "words.finish"]
        for actions, body, code, error, hooks in [
            ("", "", 0, None, all_hooks),
            ("words.init=error,words.finish=error", "", 1, "ValueError: words.init", ["words.init", "words.finish"]),
            ("counts.init=panic,counts.finish=error,words.finish=error", "", 1, "Error: Rust native library panicked", all_hooks),
            ("counts.finish=error,words.finish=panic", "", 1, "ValueError: counts.finish", all_hooks),
            ("counts.finish=error,words.finish=panic", "error", 1, "ValueError: body failed", all_hooks),
            ("counts.finish=panic", "exit", 7, None, all_hooks),
        ]:
            child_env = {**consume["env"], "XBN_TEST_SDK_HOOKS": actions, "XBN_TEST_SDK_BODY": body,
                         "XBN_TEST_SDK_DROPS": "1"}
            result = subprocess.run([lifetime_exe], cwd=app, env=child_env, text=True, capture_output=True)
            assert result.returncode == code, result
            assert [line[5:] for line in result.stderr.splitlines() if line.startswith("hook:")] == hooks, result
            if error:
                assert any(line.endswith(error) for line in result.stderr.splitlines()), result
            drops = [line for line in result.stderr.splitlines() if line.startswith("drop:counter:")]
            assert drops == ([] if actions.startswith("words.init=error") else ["drop:counter:123"]), result
            exits = [line for line in result.stderr.splitlines() if line.startswith("exit:counter:")]
            assert exits == ([] if ".init=" in actions else ["exit:counter:123"]), result
            # The native iterator dies at the inner for exit, before the
            # original context manager runs its own exit.
            cleanup = [line for line in result.stderr.splitlines()
                       if line.startswith(("drop:stream:", "exit:counter:"))]
            assert cleanup == ([] if ".init=" in actions else
                               ["drop:stream:1234", "exit:counter:123"]), result
            assert "生存オブジェクト" not in result.stderr, result
        # Source-backed and independently built Rust modules share one XBN runtime.
        source = app / "numbers.xbn"
        source.write_text("pub func twice(value: int) -> int\n    return value * 2\nendfunc\n")
        run(args.xbn, "build", "--emit=lib", source.name, "-o", libs / "numbers.xbn.lib", **consume)
        source.unlink()
        with (app / "xbn.toml").open("a") as manifest:
            manifest.write('\nnumbers = "lib/numbers.xbn.lib"\n')
        mixed = app / "mixed.xbn"
        mixed.write_text("import numbers\nimport words\nimport counts\nimport foreign\nfunc main()\n"
                         '    print(words.decorate("ok"), numbers.twice(counts.sum_values("3,7")))\n'
                         '    print(numbers.twice(words.sample(6).id))\n'
                         '    let copied = words.echo_ints([11, 13])\n'
                         '    print(numbers.twice(copied[1]))\n'
                         '    let counter = words.new_counter(10)\n'
                         '    print(numbers.twice(counter.add(amount=2).value()), foreign.counter_get(foreign.new_counter(8)))\n'
                         '    let total = 0\n'
                         '    for value in counter.numbers(count=2)\n'
                         '        total += numbers.twice(value)\n'
                         '    next\n'
                         '    print(total)\nendfunc\n')
        mixed_output = "[ok] 20\n12\n26\n24 8\n50\n"
        assert run(args.xbn, "run", mixed.name, capture_output=True, **consume).stdout == mixed_output
        mixed_exe = app / ("mixed-app.exe" if os.name == "nt" else "mixed-app")
        run(args.xbn, "build", mixed.name, "-o", mixed_exe, **consume)
        run(sys.executable, ROOT / "tests/thread-integration.py", args.xbn, "--sdk-app", app, **consume)
        shutil.rmtree(libs)
        assert run(mixed_exe, capture_output=True, **consume).stdout == mixed_output
        assert run(exe, capture_output=True, **consume).stdout == expected
    print("SDK: native libraries, metadata, shared references, streams, exceptions and standalone execution passed")


if __name__ == "__main__":
    main()
