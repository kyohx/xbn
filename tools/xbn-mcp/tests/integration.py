#!/usr/bin/env python3
"""Exercise the stdio protocol and the real compiler, without an AI service."""
import argparse
import json
import os
from pathlib import Path
import statistics
import shutil
import subprocess as sp
import tempfile
import time


class Client:
    def __init__(self, server, repo, project, xbn, timeout=10, modern=False):
        self.proc = sp.Popen([str(server), "--repo", str(repo), "--project-root",
                              str(project), "--xbn", str(xbn), "--timeout-seconds", str(timeout)],
                             stdin=sp.PIPE, stdout=sp.PIPE, text=True, encoding="utf-8")
        self.serial = 0
        self.modern = modern
        if modern:
            result = self.request("server/discover", {})["result"]
            assert "2026-07-28" in result["supportedVersions"], result
            assert "rg" in result["instructions"] and "xbn check directly" in result["instructions"], result
            return
        result = self.request("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                             "clientInfo": {"name": "xbn-mcp-test", "version": "1"}})
        assert result["result"]["serverInfo"]["name"] == "xbn-mcp", result
        assert "rg" in result["result"]["instructions"] and "xbn check directly" in result["result"]["instructions"], result
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def send(self, value):
        self.proc.stdin.write(json.dumps(value, ensure_ascii=False) + "\n")
        self.proc.stdin.flush()

    def request(self, method, params):
        self.serial += 1
        if self.modern:
            params = dict(params, _meta={"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                                        "io.modelcontextprotocol/clientCapabilities": {},
                                        "io.modelcontextprotocol/clientInfo": {"name": "xbn-mcp-test", "version": "1"}})
        self.send({"jsonrpc": "2.0", "id": self.serial, "method": method, "params": params})
        line = self.proc.stdout.readline()
        assert line, "MCP EOF"
        result = json.loads(line)
        assert result["id"] == self.serial, result
        return result

    def call(self, name, **arguments):
        return self.request("tools/call", {"name": name, "arguments": arguments})

    def value(self, name, **arguments):
        result = self.call(name, **arguments)["result"]
        assert not result.get("isError"), result
        return result["structuredContent"]

    def close(self):
        self.proc.stdin.close()
        assert self.proc.wait(timeout=15) == 0

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.proc.poll() is None:
            self.close()


def failed(result):
    return "error" in result or result.get("result", {}).get("isError", False)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--server", type=Path, required=True)
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--xbn", type=Path, required=True)
    args = parser.parse_args()
    server, repo, xbn = (p.resolve() for p in (args.server, args.repo, args.xbn))
    with tempfile.TemporaryDirectory(prefix="xbn-mcp-test-") as td:
        base = Path(td).resolve()
        project = base / "project"
        project.mkdir()
        (project / "ok.xbn").write_text("func main()\n    print(42)\nendfunc\n")
        (project / "syntax.xbn").write_text("func main(\nendfunc\n")
        (project / "type.xbn").write_text('func main()\n    let x: int = "s"\nendfunc\n')
        (project / "main.xbn").write_text("import .bad\nfunc main()\nendfunc\n")
        (project / "bad.xbn").write_text("pub func broken() -> int\n    return false\nendfunc\n")
        with Client(server, repo, project, xbn) as client:
            assert {t["name"] for t in client.request("tools/list", {})["result"]["tools"]} == {
                "search_reference", "search_examples", "check"}
            for term in ("thread.spawn", "ValueError", "ContextManager", "is_closed"):
                value = client.value("search_reference", query=term)
                assert value["results"] and value["reference_version"], value
                assert all("DESIGN" not in hit["path"] for hit in value["results"])
            assert client.value("search_examples", query="thread.spawn")["results"]
            assert not client.value("search_reference", query="zzzz-no-such-symbol")["results"]
            assert failed(client.call("not-a-tool"))
            assert failed(client.call("search_reference", query=123))
            assert failed(client.call("search_examples", query="word", limit=11))
            assert failed(client.call("search_reference", query="x" * 513))
            assert failed(client.call("check", path="ok.xbn", extra="bad"))
            for file in ("ok.xbn", "syntax.xbn", "type.xbn", "main.xbn"):
                direct = sp.run([str(xbn), "check", str(project / file)], capture_output=True, text=True)
                result = client.value("check", path=file)
                assert result["success"] == (direct.returncode == 0), (file, direct.stderr, result)
                if not result["success"]:
                    assert result["diagnostic"]["raw"] == direct.stderr.strip(), (file, direct.stderr, result)
                    assert result["diagnostic"]["line"] and result["diagnostic"]["column"]
            huge = project / "huge.xbn"
            huge.write_bytes(b"x" * ((2 << 20) + 1))
            assert failed(client.call("check", path="huge.xbn"))
            huge.unlink()
            assert failed(client.call("check", path="../escape.xbn"))
            assert failed(client.call("check", path=str(base / "escape.xbn")))
            # Oversized transport frame should be rejected without killing a working connection.
            assert failed(client.call("search_reference", query="x" * 70000))
            assert client.value("check", path="ok.xbn")["success"]
            outside = base / "escape.xbn"
            outside.write_text("func main()\n    print(7654321)\nendfunc\n")
            (project / "symlink.xbn").symlink_to(outside)
            assert failed(client.call("check", path="symlink.xbn"))
            (project / "symlink.xbn").unlink()
            outside_lib = base / "escape.xbn.lib"
            outside_lib.write_bytes(b"outside")
            (project / "xbn.toml").write_text('[dependencies]\nbad = "../escape.xbn.lib"\n')
            assert failed(client.call("check", path="ok.xbn"))
            (project / "xbn.toml").write_text(f'[dependencies]\nbad = "{outside_lib}"\n')
            assert failed(client.call("check", path="ok.xbn"))
            (project / "escape.xbn.lib").symlink_to(outside_lib)
            (project / "xbn.toml").write_text('[dependencies]\nbad = "escape.xbn.lib"\n')
            assert failed(client.call("check", path="ok.xbn"))
            (project / "escape.xbn.lib").unlink()
            (project / "xbn.toml").unlink()
            # A genuine XBN library dependency inside the approved root.
            libdir = project / "lib"
            libdir.mkdir()
            libsrc = libdir / "meter.xbn"
            library = libdir / "meter.xbn.lib"
            libsrc.write_text("pub func value() -> int\n    return 42\nendfunc\n")
            sp.run([str(xbn), "build", "--emit=lib", str(libsrc), "-o", str(library)], check=True)
            nested = project / "src"
            nested.mkdir()
            entry = nested / "main.xbn"
            entry.write_text("import meter\nfunc main()\n    print(meter.value())\nendfunc\n")
            for libpath in ("lib/meter.xbn.lib", str(library)):
                (project / "xbn.toml").write_text('[dependencies]\nmeter = ' + json.dumps(libpath) + '\n')
                sp.run([str(xbn), "check", str(entry)], check=True)
                assert client.value("check", path="src/main.xbn")["success"]
            # Do not lexically erase an invalid or linked directory before `..`.
            (project / "alias").symlink_to(base, target_is_directory=True)
            for badpath in ("missing/../lib/meter.xbn.lib", "alias/../lib/meter.xbn.lib"):
                (project / "xbn.toml").write_text('[dependencies]\nmeter = ' + json.dumps(badpath) + '\n')
                direct = sp.run([str(xbn), "check", str(entry)], capture_output=True)
                assert direct.returncode != 0, badpath
                assert failed(client.call("check", path="src/main.xbn")), badpath
            (project / "alias").unlink()
            # A real directory followed by '..' is a valid relative dependency.
            (project / "xbn.toml").write_text('[dependencies]\nmeter = "src/../lib/meter.xbn.lib"\n')
            assert client.value("check", path="src/main.xbn")["success"]
            (project / "xbn.toml").unlink()
            # Directory symlink is prohibited too.
            (project / "escape-dir").symlink_to(base, target_is_directory=True)
            assert failed(client.call("check", path="escape-dir/escape.xbn"))
            (project / "escape-dir").unlink()
            # Normal file content remains unchanged.
            assert (project / "ok.xbn").read_text() == "func main()\n    print(42)\nendfunc\n"
            for tool, params in (("search_reference", {"query": "thread.spawn"}),
                                 ("search_examples", {"query": "thread.spawn"}),
                                 ("check", {"path": "ok.xbn"})):
                timings = []
                for _ in range(21):
                    before = time.perf_counter()
                    client.value(tool, **params)
                    timings.append((time.perf_counter() - before) * 1000)
                print(f"{tool}: median={statistics.median(timings):.3f} ms, min={min(timings):.3f}, max={max(timings):.3f}")
        with Client(server, repo, project, xbn, modern=True) as client:
            assert client.request("tools/list", {})["result"]["tools"]
            assert client.value("search_reference", query="thread.spawn")["results"]
            assert client.value("search_examples", query="hello")["results"]
            assert client.value("check", path="ok.xbn")["success"]
        # Search reads the explicitly configured checkout on each call.
        reference = base / "reference"
        reference.mkdir()
        shutil.copytree(repo / "docs", reference / "docs")
        shutil.copytree(repo / "examples", reference / "examples")
        shutil.copy(repo / "Cargo.toml", reference / "Cargo.toml")
        with Client(server, reference, project, xbn) as client:
            assert not client.value("search_reference", query="test-live-reference-marker")["results"]
            with (reference / "docs/XBN-LANGUAGE-SPEC.md").open("a") as f:
                f.write("\n## test-live-reference-marker\nUpdated content\n")
            assert client.value("search_reference", query="test-live-reference-marker")["results"]
        if os.name == "posix":
            # A controlled executable stays in its own process; timeout must kill and reap it.
            fake = base / "slow-compiler"
            pidfile = base / "pid"
            fake.write_text(f'#!/bin/sh\nif [ "$1" = "--version" ]; then echo "XBN v0.0.0"; exit; fi\necho $$ > "{pidfile}"\nwhile :; do :; done\n')
            fake.chmod(0o700)
            with Client(server, repo, project, fake, timeout=1) as client:
                result = client.call("check", path="ok.xbn")
                assert failed(result) and "timed out" in str(result), result
                pid = int(pidfile.read_text())
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    pass
                else:
                    raise AssertionError("compiler child survived timeout")
                # Server is still responsive.
                assert client.value("search_examples", query="hello")["results"]
            fake.write_text(f'#!/bin/sh\nif [ "$1" = "--version" ]; then echo "XBN v0.0.0"; exit; fi\necho $$ > "{pidfile}"\nwhile :; do printf "%1024s" x; done\n')
            with Client(server, repo, project, fake, timeout=3) as client:
                result = client.call("check", path="ok.xbn")
                assert failed(result) and "output limit exceeded" in str(result), result
                pid = int(pidfile.read_text())
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    pass
                else:
                    raise AssertionError("compiler child survived output limit")
                assert client.value("search_examples", query="hello")["results"]
            fake.write_text('#!/bin/sh\nif [ "$1" = "--version" ]; then echo "XBN v0.0.0"; fi\n')
            with Client(server, repo, project, fake) as client:
                r = client.value("check", path="ok.xbn")
                assert not r["version_match"] and r["warning"]
        print("MCP stdio integration passed")


if __name__ == "__main__":
    main()
