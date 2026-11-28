#!/usr/bin/env python3
"""Cache identities, bounded retention, and observable restore results for Linux CI."""

import argparse
from collections import defaultdict
import hashlib
import json
import os
from pathlib import Path
import re
import sys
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
    match = MANAGED.match(key)
    if not match:
        return None
    return ("smoke" if match[3] else "rust", next(v for v in match.groups() if v))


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
    return {"rust-prefix": rust, "rust-key": rust + commit,
            "smoke-prefix": smoke, "smoke-key": smoke + commit}


class GitHub:
    def __init__(self, repository):
        if not re.fullmatch(r"[\w.-]+/[\w.-]+", repository):
            raise ValueError("invalid repository")
        self.base = os.environ.get("GITHUB_API_URL", "https://api.github.com")
        self.repository = repository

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
        except urllib.error.HTTPError as error:
            error.reason = f"{method} {path}: {error.reason}"
            raise
        return json.loads(data) if data else None

    def caches(self):
        entries = {}
        page = 1
        while True:
            data = self.request("actions/caches", key="linux-", per_page=100,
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


def maintain(api, ref, protected, write, observe=lambda event: None):
    before = api.caches()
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
    after = totals(api.caches()) if deleted else totals(before)
    observe({"after": after})
    return {"before": totals(before), "after": after,
            "deleted": deleted, "write": write, "ref": ref}


def restore_result(primary, matched):
    return "cold" if not matched else "exact" if primary == matched else "prefix"


def summary(metrics):
    for kind, label in [("rust", "Rust"), ("smoke", "Smoke")]:
        primary = os.environ.get(f"{kind.upper()}_KEY", "")
        matched = os.environ.get(f"{kind.upper()}_MATCH", "")
        print(f"{label} cache: **{restore_result(primary, matched)}**\n")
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
            print("| Linux archives | Count | Bytes |\n| --- | ---: | ---: |")
            for phase in ("before", "after"):
                print(f"| {phase} | {inventory[phase]['count']} | {inventory[phase]['bytes']} |")
            print(f"\nRemoved archives: {len(inventory['deleted'])}; write enabled: {inventory['write']}\n")
        else:
            print("Cache inventory unavailable; see the maintenance warning.\n")
    if (path := metrics / "cache-kib.tsv").exists():
        print("Local cache sizes (KiB, before compression):\n\n```text")
        print(path.read_text(), end="")
        print("```\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    keys = sub.add_parser("keys")
    keys.add_argument("--arch", required=True)
    keys.add_argument("--image", required=True)
    keys.add_argument("--commit", required=True)
    keys.add_argument("--root", type=Path, default=Path("."))
    maintenance = sub.add_parser("maintain")
    maintenance.add_argument("--ref", required=True)
    maintenance.add_argument("--protected", nargs=2, required=True)
    maintenance.add_argument("--metrics", type=Path, required=True)
    maintenance.add_argument("--write", action="store_true")
    report = sub.add_parser("summary")
    report.add_argument("--metrics", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "keys":
        for key, value in identities(args.root, args.arch, args.image, args.commit).items():
            print(f"{key}={value}")
    elif args.command == "summary":
        try:
            summary(args.metrics)
        except (OSError, ValueError, KeyError) as error:
            print(f"::warning::Cache summary unavailable: {error}", file=sys.stderr)
    else:
        try:
            result = maintain(GitHub(os.environ["GITHUB_REPOSITORY"]), args.ref,
                              set(args.protected), args.write,
                              lambda event: print(json.dumps(event, indent=2), flush=True))
        except (OSError, ValueError, KeyError) as error:
            # Cache telemetry/cleanup must not hide a successful or failed test result.
            print(f"::warning::Cache maintenance unavailable: {error}", file=sys.stderr)
            result = {"error": str(error)}
        try:
            args.metrics.mkdir(parents=True, exist_ok=True)
            (args.metrics / "cache-inventory.json").write_text(json.dumps(result, indent=2) + "\n")
        except OSError as error:
            print(f"::warning::Cache inventory could not be written: {error}", file=sys.stderr)


if __name__ == "__main__":
    main()
