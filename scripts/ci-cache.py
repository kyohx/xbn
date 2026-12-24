#!/usr/bin/env python3
"""Cache identities, bounded retention, and observable restore results for CI."""

import argparse
from collections import defaultdict
import hashlib
from http.client import IncompleteRead
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request


MANAGED = re.compile(
    r"^(?:linux-v[23]-(arm64|amd64)-sccache-0\.20\.0-"
    r"|linux-(arm64|amd64)-sccache-0\.20\.0-"
    r"|linux-smoke-v[12]-(arm64|amd64)-release-track-allocations-)"
)


def family(key):
    match = re.match(r"^(linux|macos|windows)-standalone-v1-(arm64|amd64|x86_64)-", key)
    if match:
        return (match[1], match[2], "standalone")
    match = MANAGED.match(key)
    if match:
        return ("linux", next(v for v in match.groups() if v),
                "smoke" if match[3] else "rust")
    match = re.match(
        r"^(macos|windows)-(rust|smoke)-v1-(arm64|x86_64)-", key)
    if match and (match[1] != "windows" or match[3] == "x86_64"):
        return (match[1], match[3], match[2])
    return None


def identities(root, arch, image, commit):
    if arch not in ("arm64", "amd64") or not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid cache architecture or commit")
    # Package versions and dependency lists do not define compiler compatibility.
    profiles = tomllib.loads((root / "Cargo.toml").read_text()).get("profile", {})
    inputs = [image, (root / "rust-toolchain.toml").read_text(),
              (root / "compose.yaml").read_text(), json.dumps(profiles, sort_keys=True)]
    digest = hashlib.sha256(json.dumps(inputs).encode()).hexdigest()[:24]
    rust = f"linux-v3-{arch}-sccache-0.20.0-{digest}-"
    smoke = f"linux-smoke-v2-{arch}-release-track-allocations-{digest}-"
    result = {"rust-prefix": rust, "rust-key": rust + commit,
              "smoke-prefix": smoke, "smoke-key": smoke + commit}
    result.update(standalone_identity(root, "linux", arch, inputs, commit))
    return result


def native_identities(root, system, arch, environment, commit):
    targets = {("macos", "arm64"): "aarch64-apple-darwin",
               ("windows", "x86_64"): "x86_64-pc-windows-msvc"}
    if (system, arch) not in targets or not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid native cache target or commit")
    if not environment.strip():
        raise ValueError("native SDK/compiler identity is required")
    profiles = tomllib.loads((root / "Cargo.toml").read_text()).get("profile", {})
    inputs = [environment, targets[system, arch],
              (root / "rust-toolchain.toml").read_text(), profiles,
              "release", "xb-runtime/track-allocations", os.environ.get("SCCACHE_VERSION", ""),
              {name: os.environ.get(name, "") for name in (
                  "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET",
                  "MACOSX_DEPLOYMENT_TARGET", "CC", "CXX", "CFLAGS", "LDFLAGS")}]
    digest = hashlib.sha256(json.dumps(inputs, sort_keys=True).encode()).hexdigest()[:24]
    result = {}
    for kind in ("rust", "smoke"):
        prefix = f"{system}-{kind}-v1-{arch}-release-track-allocations-{digest}-"
        result.update({f"{kind}-prefix": prefix, f"{kind}-key": prefix + commit})
    result.update(standalone_identity(root, system, arch, inputs, commit))
    return result


BUILD_ENVIRONMENT = (
    "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET",
    "MACOSX_DEPLOYMENT_TARGET", "SDKROOT", "DEVELOPER_DIR", "CC", "CXX",
    "CFLAGS", "CXXFLAGS", "LDFLAGS", "CARGO_PROFILE_RELEASE_LTO",
    "CARGO_PROFILE_DISTRIBUTION_RUNTIME_LTO",
)


def standalone_identity(root, system, arch, environment, commit):
    recipes = {
        "linux": ("build-linux-standalone.sh", "build-cached-standalone.py", "package-linux-runtime.py"),
        "macos": ("build-macos-standalone.sh", "package-macos-bundle.py",
                  "build-local.py", "build-cached-standalone.py"),
        "windows": ("build-windows-standalone.py", "build-cached-windows.py", "build-local.py"),
    }
    recipe = [(root / "scripts" / name).read_text()
              for name in (*recipes[system], "build_cache.py", "ci-timing.sh")]
    conditions = {name: value for name, value in os.environ.items()
                  if name in BUILD_ENVIRONMENT or name.startswith(("CARGO_TARGET_", "CC_", "AR_", "CFLAGS_"))}
    digest = hashlib.sha256(json.dumps([environment, recipe, conditions], sort_keys=True).encode()).hexdigest()[:24]
    prefix = f"{system}-standalone-v1-{arch}-{digest}-"
    return {"standalone-prefix": prefix, "standalone-key": prefix + commit}


class GitHub:
    def __init__(self, repository, system="linux"):
        if not re.fullmatch(r"[\w.-]+/[\w.-]+", repository):
            raise ValueError("invalid repository")
        self.base = os.environ.get("GITHUB_API_URL", "https://api.github.com")
        self.repository = repository
        if system not in ("linux", "macos", "windows"):
            raise ValueError("invalid cache OS")
        self.system = system

    def request(self, path, method="GET", **query):
        url = f"{self.base}/repos/{self.repository}/{path}"
        if query:
            url += "?" + urllib.parse.urlencode(query)
        headers = {"Accept": "application/vnd.github+json",
                   "X-GitHub-Api-Version": "2026-03-10"}
        if token := os.environ.get("GH_TOKEN"):
            headers["Authorization"] = f"Bearer {token}"
        request = urllib.request.Request(url, headers=headers, method=method)
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                data = response.read()
        except (OSError, IncompleteRead) as error:
            # HTTPError.reason is read-only; preserve the exception and status.
            error.add_note(f"{method} {path}")
            raise
        return json.loads(data) if data else None

    def caches(self):
        entries = {}
        page = 1
        while True:
            data = self.request("actions/caches", key=f"{self.system}-", per_page=100,
                                page=page, sort="created_at", direction="desc")
            for entry in data["actions_caches"]:
                entries[entry["id"]] = entry
            if len(data["actions_caches"]) < 100:
                return list(entries.values())
            page += 1


def totals(entries):
    return {"count": len(entries), "bytes": sum(e["size_in_bytes"] for e in entries),
            "entries": entries}


def prune_candidates(entries, ref, protected, closed_refs, keep=2):
    if keep < 2:
        raise ValueError("retain the current snapshot and at least one fallback")
    groups = defaultdict(list)
    deletions = {}
    for entry in entries:
        kind = family(entry["key"])
        if kind is None:
            continue
        if entry["ref"] in closed_refs and entry["ref"] != ref:
            deletions[entry["id"]] = "closed pull request"
        elif entry["ref"] == ref:
            groups[kind].append(entry)
    for candidates in groups.values():
        current = [e for e in candidates if e["key"] in protected]
        # A failed/racing upload must never cause existing fallbacks to be removed.
        if not current:
            continue
        others = sorted((e for e in candidates if e not in current),
                        key=lambda e: (e["created_at"], e["id"]), reverse=True)
        for entry in others[max(0, keep - len(current)):]:
            deletions[entry["id"]] = "generation limit"
    return deletions


def maintain(api, ref, protected, write, observe=lambda event: None, excluded=()):
    # Native jobs own only their OS/CPU families. Preserve Linux's existing
    # closed-PR cleanup across both Linux CPUs.
    scope = {family(key) for key in protected} - {None}

    def scoped_caches():
        entries = [e for e in api.caches() if not (family(e["key"]) and family(e["key"])[2] in excluded)]
        if scope and all(kind[0] != "linux" for kind in scope):
            entries = [e for e in entries if family(e["key"]) in scope]
        return entries

    before = scoped_caches()
    observe({"before": totals(before), "write": write, "ref": ref})
    closed = set()
    if write:
        refs = {e["ref"] for e in before if family(e["key"]) and e["ref"] != ref}
        for candidate in sorted(refs):
            if match := re.fullmatch(r"refs/pull/(\d+)/merge", candidate):
                if api.request(f"pulls/{match[1]}")["state"] == "closed":
                    closed.add(candidate)
    plan = prune_candidates(before, ref, protected, closed) if write else {}
    deleted = []
    for cache_id, reason in plan.items():
        try:
            api.request(f"actions/caches/{cache_id}", method="DELETE")
        except urllib.error.HTTPError as error:
            if error.code != 404:
                raise
        deleted.append({"id": cache_id, "reason": reason})
        observe({"deleted": deleted[-1]})
    after = totals(scoped_caches()) if deleted else totals(before)
    observe({"after": after})
    return {"before": totals(before), "after": after,
            "deleted": deleted, "write": write, "ref": ref}


def restore_result(primary, matched):
    return "cold" if not matched else "exact" if primary == matched else "prefix"


def summary(metrics):
    kinds = [("rust", "Rust"), ("smoke", "Smoke")]
    if os.environ.get("STANDALONE_KEY"):
        kinds.append(("standalone", "Standalone"))
    for kind, label in kinds:
        primary = os.environ.get(f"{kind.upper()}_KEY", "")
        matched = os.environ.get(f"{kind.upper()}_MATCH", "")
        state = restore_result(primary, matched)
        if kind == "standalone" and os.environ.get("STANDALONE_CACHE_ENABLED") != "true":
            state = "disabled"
        print(f"{label} cache: **{state}**\n")
        print(f"Restored key: `{matched or 'none'}`\n\nSave key: `{primary}`\n")
    print("| Phase | Seconds | Exit status |\n| --- | ---: | ---: |")
    if (path := metrics / "phases.tsv").exists():
        for line in path.read_text().splitlines():
            phase, seconds, status = line.split("\t")
            print(f"| {phase} | {seconds} | {status} |")
    print("\nSmoke total includes its build and execution phases. Cache restore/save are separate job steps.\n")
    if (path := metrics / "sccache.txt").exists():
        counts = {}
        for line in path.read_text().splitlines():
            if match := re.fullmatch(r"Cache (hits|misses)\s+(\d+)\s*", line):
                counts[match[1]] = int(match[2])
        print(f"sccache hits: {counts.get('hits', 'unavailable')}; misses: {counts.get('misses', 'unavailable')}\n")
    if (path := metrics / "cache-inventory.json").exists():
        inventory = json.loads(path.read_text())
        if "before" in inventory:
            print("| Cache archives | Count | Bytes |\n| --- | ---: | ---: |")
            for phase in ("before", "after"):
                print(f"| {phase} | {inventory[phase]['count']} | {inventory[phase]['bytes']} |")
            print(f"\nRemoved archives: {len(inventory['deleted'])}; write enabled: {inventory['write']}\n")
        else:
            print("Cache inventory unavailable; see the maintenance warning.\n")
    if (path := metrics / "cache-kib.tsv").exists():
        print("Local cache sizes (KiB, before compression):\n\n```text")
        print(path.read_text(), end="")
        print("```\n")


def record_timing(metrics, phase, seconds, status):
    try:
        metrics.mkdir(parents=True, exist_ok=True)
        with (metrics / "phases.tsv").open("a", encoding="utf-8") as output:
            output.write(f"{phase}\t{seconds:.3f}\t{status}\n")
    except OSError as error:
        print(f"::warning::Phase timing unavailable: {error}", file=sys.stderr)


def run_phase(metrics, phase, command):
    started = time.monotonic()
    try:
        status = subprocess.call(command)
    except OSError as error:
        print(f"Could not run {command[0]}: {error}", file=sys.stderr)
        status = 127
    record_timing(metrics, phase, time.monotonic() - started, status)
    return status


def measure(metrics, paths):
    # Flush the server before the cache action archives its local files.
    try:
        metrics.mkdir(parents=True, exist_ok=True)
        with (metrics / "sccache.txt").open("w", encoding="utf-8") as output:
            subprocess.run(["sccache", "--show-stats"], stdout=output,
                           stderr=subprocess.STDOUT, check=True)
    finally:
        subprocess.run(["sccache", "--stop-server"], check=True)
    with (metrics / "cache-kib.tsv").open("w", encoding="utf-8") as output:
        for path in paths:
            size = sum(p.stat().st_size for p in path.rglob("*") if p.is_file())
            output.write(f"{(size + 1023) // 1024}\t{path}\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    keys = sub.add_parser("keys")
    keys.add_argument("--arch", required=True)
    keys.add_argument("--os", choices=("linux", "macos", "windows"), default="linux")
    keys.add_argument("--image")
    keys.add_argument("--environment")
    keys.add_argument("--commit", required=True)
    keys.add_argument("--root", type=Path, default=Path("."))
    maintenance = sub.add_parser("maintain")
    maintenance.add_argument("--ref", required=True)
    maintenance.add_argument("--protected", nargs="+", required=True)
    maintenance.add_argument("--metrics", type=Path, required=True)
    maintenance.add_argument("--write", action="store_true")
    maintenance.add_argument("--exclude", action="append", default=[])
    maintenance.add_argument("--os", choices=("linux", "macos", "windows"), default="linux")
    report = sub.add_parser("summary")
    report.add_argument("--metrics", type=Path, required=True)
    run = sub.add_parser("run")
    run.add_argument("--metrics", type=Path, required=True)
    run.add_argument("--phase", required=True)
    run.add_argument("argv", nargs=argparse.REMAINDER)
    sizes = sub.add_parser("measure")
    sizes.add_argument("--metrics", type=Path, required=True)
    sizes.add_argument("paths", type=Path, nargs="+")
    args = parser.parse_args()
    if args.command == "keys":
        if args.os == "linux":
            if not args.image:
                parser.error("Linux keys require --image")
            result = identities(args.root, args.arch, args.image, args.commit)
        else:
            result = native_identities(args.root, args.os, args.arch,
                                       args.environment or "", args.commit)
        for key, value in result.items():
            print(f"{key}={value}")
    elif args.command == "run":
        command = args.argv[1:] if args.argv[:1] == ["--"] else args.argv
        if not command:
            parser.error("run requires a command")
        return run_phase(args.metrics, args.phase, command)
    elif args.command == "measure":
        try:
            measure(args.metrics, args.paths)
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            print(f"::warning::Cache measurements unavailable: {error}", file=sys.stderr)
    elif args.command == "summary":
        try:
            summary(args.metrics)
        except (OSError, ValueError, KeyError) as error:
            print(f"::warning::Cache summary unavailable: {error}", file=sys.stderr)
    else:
        try:
            result = maintain(GitHub(os.environ["GITHUB_REPOSITORY"], args.os), args.ref,
                              set(args.protected), args.write,
                              lambda event: print(json.dumps(event, indent=2), flush=True),
                              excluded=args.exclude)
        except (OSError, IncompleteRead, ValueError, KeyError) as error:
            # Cache telemetry/cleanup must not hide a successful or failed test result.
            message = ": ".join([*getattr(error, "__notes__", ()), str(error)])
            print(f"::warning::Cache maintenance unavailable: {message}", file=sys.stderr)
            result = {"error": message}
        try:
            args.metrics.mkdir(parents=True, exist_ok=True)
            (args.metrics / "cache-inventory.json").write_text(json.dumps(result, indent=2) + "\n")
        except OSError as error:
            print(f"::warning::Cache inventory could not be written: {error}", file=sys.stderr)


if __name__ == "__main__":
    sys.exit(main())
