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
import shutil
import subprocess
import sys
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request


# Accept only complete keys produced by this CI, including its old Linux schemas.
CURRENT = r"[0-9a-f]{24}-[0-9a-f]{40}"
# The incompatible environments still have separate restore prefixes. A
# publication suffix identifies compiled inputs, not the checkout commit.
# Unknown paths are included by default. These audited files are either
# prose (not read by a build) or test-only harnesses using mock commands/
# already-built XBN. Keep Rust/Cargo build drivers, the SDK fixture generator,
# any embedded documentation, and test fixtures as inputs. If an excluded
# harness/document becomes a build input, remove it from this list.
NON_BUILD_INPUTS = {
    b"docs/BUILD.md",
    b"docs/CLI.md",
    b"docs/SYNTAX-TESTING.md",
    b"docs/TEST-CI.md",
    b"docs/XBN-DESIGN-0-1.md",
    b"docs/XBN-DESIGN-0-2.md",
    b"docs/XBN-DESIGN-0-3.md",
    b"docs/XBN-EXCEPTION-REFERENCE.md",
    b"docs/XBN-LANGUAGE-SPEC.md",
    b"docs/XBN-LIBRARY-REFERENCE.md",
    b"docs/XBN-PITFALLS.md",
    b"docs/XBN-STANDARD-LIBRARY.md",
    b"tests/ci-scripts.py",
    b"tests/local-build-test.py",
    b"tests/fuzz-runner-test.py",
    b"tests/stdlib-runner-test.py",
    b"tests/check-smoke.sh",
    b"tests/diagnostics-smoke.sh",
    b"tests/examples-smoke.py",
    b"tests/gc-smoke.sh",
    b"tests/imports-smoke.sh",
    b"tests/library-smoke.sh",
    b"tests/linux-collections.sh",
    b"tests/linux-functions.sh",
    b"tests/linux-language.sh",
    b"tests/linux-standalone.sh",
    b"tests/linux-stdlib.sh",
    b"tests/linux-test-module.sh",
    b"tests/run-smoke.sh",
    b"tests/runner-smoke.sh",
    b"tests/standalone-execution.sh",
    b"tests/stdlib-smoke.py",
    b"tests/tcp-chat.py",
    b"tests/thread-integration.py",
    b"tests/windows-smoke.ps1",
    b"tests/windows-smoke.py",
}
REFRESH_SECONDS = 14 * 24 * 60 * 60
# Bump explicitly if measurement demonstrates that an otherwise identical
# input snapshot needs rebuilding. Do not use misses alone as a save trigger.
CACHE_REFRESH_REVISION = 1


def publication_generation(root, commit, *, now=None):
    """Hash the complete Git tree except reviewed non-build inputs."""
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid checkout commit")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    if head != commit:
        raise ValueError("cache identity commit differs from checkout HEAD")
    # CI keys describe the actual checked-out tracked files, not a different
    # commit or a modified worktree. Check the index independently: staged
    # changes can be canceled by opposite worktree changes.
    subprocess.run(["git", "diff", "--cached", "--quiet", "--no-ext-diff", commit, "--"],
                   cwd=root, check=True)
    subprocess.run(["git", "diff", "--quiet", "--no-ext-diff", commit, "--"],
                   cwd=root, check=True)
    tree = subprocess.check_output(["git", "ls-tree", "-r", "-z", "--full-tree", commit],
                                   cwd=root)
    if not tree or not tree.endswith(b"\0"):
        raise ValueError("incomplete cache input tree")
    # An exact key is immutable; a bounded epoch permits periodic enrichment
    # even if all build inputs remain unchanged. One key per 14-day UTC bucket,
    # not one per workflow run. A cold restore is still saved immediately.
    epoch = int((time.time() if now is None else now) // REFRESH_SECONDS)
    digest = hashlib.sha256(f"xbn-input-v1:{CACHE_REFRESH_REVISION}:{epoch}\0".encode())
    for entry in tree.split(b"\0")[:-1]:
        _, path = entry.split(b"\t", 1)
        if path not in NON_BUILD_INPUTS:
            digest.update(entry + b"\0")
    return digest.hexdigest()[:40]


OLD_HASHES = r"[0-9a-f]{64}-[0-9a-f]{64}"
LINUX_SCHEMAS = (
    ("rust", rf"linux-v3-(arm64|amd64)-sccache-0\.20\.0-{CURRENT}"),
    ("rust", rf"linux-v2-(arm64|amd64)-sccache-0\.20\.0-{OLD_HASHES}-[0-9a-f]{{40}}"),
    ("rust", rf"linux-(arm64|amd64)-sccache-0\.20\.0-{OLD_HASHES}"),
    ("smoke", rf"linux-smoke-v2-(arm64|amd64)-release-track-allocations-{CURRENT}"),
    ("smoke", rf"linux-smoke-v1-(arm64|amd64)-release-track-allocations-{OLD_HASHES}-[0-9a-f]{{40}}"),
)


def family(key):
    for kind, schema in LINUX_SCHEMAS:
        if match := re.fullmatch(schema, key):
            return ("linux", match[1], kind)
    match = re.fullmatch(rf"(linux|macos|windows)-standalone-v1-(arm64|amd64|x86_64)-{CURRENT}", key)
    if match and (match[1], match[2]) in BUDGET:
        return (match[1], match[2], "standalone")
    match = re.fullmatch(rf"(macos|windows)-(rust|smoke)-v1-(arm64|x86_64)-release-track-allocations-{CURRENT}", key)
    if match and (match[1], match[3]) in BUDGET:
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

    def caches(self, *, repository_wide=False):
        entries = {}
        page = 1
        count = None
        while True:
            prefix = {} if repository_wide else {"key": f"{self.system}-"}
            data = self.request("actions/caches", **prefix, per_page=100,
                                page=page, sort="created_at", direction="desc")
            if count is not None and data["total_count"] != count:
                raise ValueError("cache inventory changed during pagination")
            count = data["total_count"]
            for entry in data["actions_caches"]:
                entries[entry["id"]] = entry
            if len(data["actions_caches"]) < 100:
                if len(entries) != count:
                    raise ValueError("incomplete cache inventory")
                return list(entries.values())
            page += 1


# Decimal bytes, conservatively below the hosted repository limit. Two measured
# snapshots per target, with room for packaging variation and unmanaged caches.
GB = 10**9
MAIN = "refs/heads/main"
BUDGET = {("linux", "arm64"): 2_150_000_000, ("linux", "amd64"): 2_250_000_000,
          ("macos", "arm64"): 2_400_000_000, ("windows", "x86_64"): 2_350_000_000}
KINDS = ("rust", "smoke", "standalone")


def reserved_upload_bytes(size):
    return size * 11 // 10 + 1024**2


def measure_archive(tar_command, compression_command, limit):
    """Return a complete reserved size, or None when it cannot fit."""
    with subprocess.Popen(tar_command, stdout=subprocess.PIPE) as archive:
        try:
            with subprocess.Popen(compression_command, stdin=archive.stdout,
                                  stdout=subprocess.PIPE) as compressed:
                # Only the compressor should retain the archive's read end.
                try:
                    archive.stdout.close()
                    size = 0
                    for chunk in iter(lambda: compressed.stdout.read(1024**2), b""):
                        size += len(chunk)
                        if limit is not None and reserved_upload_bytes(size) > limit:
                            return None
                    if compressed.wait() or archive.wait():
                        raise ValueError("cache archive measurement failed")
                    return reserved_upload_bytes(size)
                finally:
                    # Explicit children let us terminate and reap both processes
                    # on an intentional cutoff, read failure or interruption.
                    try:
                        if archive.poll() is None:
                            archive.kill()
                    finally:
                        if compressed.poll() is None:
                            compressed.kill()
        finally:
            # Also handle failure to launch the compressor.
            if archive.poll() is None:
                archive.kill()


def upload_bytes(paths, limit=None):
    """Probe the same tar/zstd inputs as actions/cache before authorizing a write."""
    if limit is not None and limit < reserved_upload_bytes(0):
        return None
    if os.name == "nt":
        tar = Path(os.environ["ProgramFiles"]) / "Git/usr/bin/tar.exe"
        cygpath = tar.with_name("cygpath.exe")
        def native_path(path):
            return subprocess.check_output([cygpath, "-u", path], text=True).strip()
    else:
        tar = shutil.which("gtar") or shutil.which("tar")
        native_path = os.fspath
    files = [Path(name).expanduser() for name in paths.splitlines() if name.strip()]
    files = [native_path(p) for p in files if p.exists()]
    zstd = shutil.which("zstd")
    if not files or not tar or not zstd:
        raise ValueError("cannot measure cache paths or tar/zstd unavailable")
    # Do not write an extra archive to disk. The final upload may vary slightly
    # (tar headers, ordering, filesystem timestamps); reserve 10% + 1 MiB.
    command = [str(tar), "--posix", "-cf", "-", "--exclude=cache.tzst", "-P",
               "--", *files]
    return measure_archive(command, [zstd, "-T0", "-c"], limit)


def available(entries, target):
    # Each platform has one writer (workflow concurrency). Charge other writers
    # their entire reservation even when the API cannot see in-flight saves.
    used = defaultdict(int)
    for e in entries:
        kind = family(e["key"])
        owner = kind[:2] if kind and kind[:2] in BUDGET else None
        used[owner] += e["size_in_bytes"]
    other = sum(max(used[t], limit) for t, limit in BUDGET.items() if t != target)
    return min(BUDGET[target], 10 * GB - used[None] - other) - used[target]


def stale_refs(api, refs):
    stale = set()
    for ref in sorted(refs):
        if match := re.fullmatch(r"refs/pull/(\d+)/merge", ref):
            if api.request(f"pulls/{match[1]}")["state"] == "closed":
                stale.add(ref)
        elif ref.startswith("refs/heads/") and ref != MAIN:
            # 404 has meaning here only for a branch in this readable repo.
            branch = urllib.parse.quote(ref.removeprefix("refs/heads/"), safe="")
            try:
                api.request(f"branches/{branch}")
            except urllib.error.HTTPError as error:
                if error.code != 404:
                    raise
                error.close()
                stale.add(ref)
    return stale


def cache_space(api, ref, keys, matched):
    """Read the inventory and calculate protected entries and available space."""
    kinds = {k: family(v) for k, v in keys.items()}
    targets = {f[:2] for f in kinds.values() if f is not None}
    if len(targets) != 1 or any(f is None or f[2] != k for k, f in kinds.items()):
        raise ValueError("invalid cache keys for writer")
    target = targets.pop()
    if len({key.rsplit("-", 1)[-1] for key in keys.values()}) != 1:
        raise ValueError("mixed cache publication generations")
    entries = api.caches(repository_wide=True)
    free = available(entries, target)
    owned = [e for e in entries if family(e["key"]) in kinds.values()]
    active = [e for e in owned if e["ref"] in {MAIN, ref}]
    keep = set()
    # Protect the newest working generation, the newest compatible generation
    # and what this run actually restored (including the previous key schema).
    newest = {}
    for e in sorted(active, key=lambda e: (e["created_at"], e["id"])):
        kind = family(e["key"])[2]
        newest[e["ref"], kind] = e["id"]
        if e["key"].startswith(keys[kind].rsplit("-", 1)[0] + "-"):
            version = e.get("version")
            newest[e["ref"], kind, "compatible", version if isinstance(version, str) else None] = e["id"]
        if e["key"] == matched.get(kind) or e["key"] == keys[kind]:
            keep.add(e["id"])
    keep.update(newest.values())
    # No branch can consume the space for the first complete main generation.
    if ref != MAIN:
        main_bytes = sum(e["size_in_bytes"] for e in entries
                         if e["ref"] == MAIN and (family(e["key"]) or ())[:2] == target)
        free -= max(0, BUDGET[target] // 2 - main_bytes)
    return target, entries, free, owned, active, keep


def retirement_candidates(api, ref, owned, keep, *, check_stale=True):
    stale = stale_refs(api, {e["ref"] for e in owned} - {MAIN, ref}) if check_stale else set()
    victims = []
    for e in owned:
        if e["id"] in keep:
            continue
        if e["ref"] in stale:
            rank = 0
        elif e["ref"] == ref:
            rank = 1
        elif ref == MAIN and not e["ref"].startswith("refs/tags/"):
            rank = 2
        else:
            continue
        victims.append((rank, e.get("last_accessed_at", e["created_at"]), e["id"], e))
    victims.sort(key=lambda item: item[:3])
    return victims


def complete_archive(entry):
    version = entry.get("version")
    size = entry.get("size_in_bytes")
    return isinstance(version, str) and bool(version.strip()) and type(size) is int and size > 0


def restored_victim(ref, keys, matched, active, kind):
    """Only a uniquely identified, locally restored main snapshot can rotate."""
    key = matched.get(kind)
    if ref != MAIN or not key or key == keys[kind] or family(key) != family(keys[kind]):
        return None
    restored = [e for e in active if e["ref"] == MAIN and e["key"] == key]
    if len(restored) != 1 or not complete_archive(restored[0]):
        return None
    return restored[0]


def incompatible_victim(ref, keys, matched, active, kind):
    """A cold restore may replace one uniquely identified incompatible main archive."""
    if ref != MAIN or matched.get(kind):
        return None
    prefix = keys[kind].rsplit("-", 1)[0] + "-"
    archive_family = [e for e in active if e["ref"] == MAIN
                      and family(e["key"]) == family(keys[kind])]
    # Any compatible key, even with ambiguous/incomplete version metadata,
    # means that this may be a restore error rather than a new environment.
    if not archive_family or any(e["key"].startswith(prefix) for e in archive_family):
        return None
    newest = max(e["created_at"] for e in archive_family)
    latest = [e for e in archive_family if e["created_at"] == newest]
    if len(latest) != 1 or not complete_archive(latest[0]):
        return None
    old = latest[0]
    if sum(e["key"] == old["key"] for e in archive_family) != 1:
        return None
    return old


def replacement_victim(ref, keys, matched, active, kind):
    return (restored_victim(ref, keys, matched, active, kind)
            or incompatible_victim(ref, keys, matched, active, kind))


def measurement_limit(api, ref, keys, matched, kind=None):
    target, _, free, owned, active, keep = cache_space(api, ref, keys, matched)
    if kind is not None and ref == MAIN and primary_exists(active, ref, keys[kind]):
        # Same-key different-version saves can succeed, but they must fit
        # without retiring anything: the service may reject an immutable key.
        return max(0, min(BUDGET[target], free))
    # For main, staleness changes the retirement order, not the total
    # available capacity. No need to query it during this read-only preflight.
    victims = retirement_candidates(api, ref, owned, keep, check_stale=ref != MAIN)
    capacity = free + sum(v[-1]["size_in_bytes"] for v in victims)
    if kind is not None and (old := replacement_victim(ref, keys, matched, active, kind)):
        capacity += old["size_in_bytes"]
    return max(0, min(BUDGET[target], capacity))


def require_current_main(api, ref, commit):
    if ref != MAIN:
        return
    remote = api.request("git/ref/heads/main")
    obj = remote.get("object") if isinstance(remote, dict) else None
    if (not isinstance(obj, dict) or remote.get("ref") != MAIN or obj.get("type") != "commit"
            or not isinstance(obj.get("sha"), str) or not re.fullmatch(r"[0-9a-f]{40}", obj["sha"])
            or commit != obj["sha"]):
        raise ValueError("cache publication skipped: this commit is not current main")


def confirm_retirements(api, ref, keys, matched, retired, size, reserved, confirmed):
    """Deletion acknowledgments are not evidence of released quota."""
    for attempt in range(3):
        _, entries, free, _, active, _ = cache_space(api, ref, keys, matched)
        if (retired.isdisjoint(e["id"] for e in entries)
                and set(confirmed) <= {e["id"] for e in active}
                and free - reserved >= size):
            return free - reserved, active
        if attempt < 2:
            time.sleep(0.5)
    raise ValueError("cache retirement or released capacity not confirmed; stopping uploads")


def primary_exists(active, ref, key):
    # The service's archive version is opaque. An existing primary key may
    # reject another save as immutable, even if the preceding restore missed.
    return any(e["ref"] == ref and e["key"] == key for e in active)


def same_archive(current, planned):
    # Last access can legitimately change; the archive identity and size must not.
    return current is not None and all(current.get(field) == planned.get(field)
                                       for field in ("id", "key", "ref", "version", "created_at", "size_in_bytes"))


def current_victim(ref, keys, matched, current_owned, current_active, current_keep, kind, rank, planned):
    if rank == 3:
        return same_archive(restored_victim(ref, keys, matched, current_active, kind), planned)
    if rank == 4:
        return same_archive(incompatible_victim(ref, keys, matched, current_active, kind), planned)
    current = next((e for e in current_owned if e["id"] == planned["id"]), None)
    return (same_archive(current, planned) and planned["id"] not in current_keep
            and (rank != 1 or planned["ref"] == ref)
            and (rank != 2 or (ref == MAIN and planned["ref"] != ref
                              and not planned["ref"].startswith("refs/tags/"))))


def admission(api, ref, keys, sizes, matched, observe=print, *, rotate=False, confirmed=(), commit=None):
    """Reserve a completed archive; main may replace only one protected archive of the same family."""
    if rotate and len(sizes) != 1:
        raise ValueError("rotation requires a single completed archive")
    target, entries, free, owned, active, keep = cache_space(api, ref, keys, matched)
    if not set(confirmed) <= {e["id"] for e in active}:
        raise ValueError("a previously confirmed cache disappeared; stopping uploads")
    # Attempt missing families before refreshing working snapshots.
    queue = sorted(sizes, key=lambda k: (bool(matched.get(k)), KINDS.index(k)))
    queue = [k for k in queue if sizes[k] <= BUDGET[target]]
    if rotate and ref == MAIN:
        queue = [k for k in queue if sizes[k] <= free or not primary_exists(active, ref, keys[k])]
    victims = []
    if queue and sum(sizes[k] for k in queue) > free:
        victims = retirement_candidates(api, ref, owned, keep)
    admitted = {}
    retired = set()
    for k in queue:
        capacity = free + sum(v[-1]["size_in_bytes"] for v in victims)
        if sizes[k] > capacity:
            old = replacement_victim(ref, keys, matched, active, k) if rotate else None
            if old is None or sizes[k] > capacity + old["size_in_bytes"]:
                continue
            # Use ordinary retirements first; this is the only protected
            # generation that may be removed before its replacement exists.
            victims.append((3 if matched.get(k) else 4, old["created_at"], old["id"], old))
        while free < sizes[k]:
            rank, _, cache_id, entry = victims.pop(0)
            if rotate and ref == MAIN:
                # Treat every pre-DELETE inventory as authoritative for both
                # remaining capacity and protection, not just the primary key.
                _, current_entries, free, current_owned, active, current_keep = cache_space(api, ref, keys, matched)
                if not set(confirmed) <= {e["id"] for e in active}:
                    raise ValueError("a previously confirmed cache disappeared; stopping uploads")
                if primary_exists(active, ref, keys[k]):
                    if retired:
                        raise ValueError("primary archive appeared after retirement; stopping uploads")
                    if free >= sizes[k]:
                        break
                    observe(f"Cache admission: {k} primary archive already exists; skipped")
                    return {}
                if free >= sizes[k]:
                    break
                if not retired.isdisjoint(e["id"] for e in current_entries):
                    raise ValueError("previous retirement not confirmed; stopping uploads")
                if not current_victim(ref, keys, matched, current_owned, active, current_keep, k, rank, entry):
                    raise ValueError("retirement candidate changed or became protected; stopping uploads")
                capacity = free + entry["size_in_bytes"] + sum(
                    v[-1]["size_in_bytes"] for v in victims
                    if current_victim(ref, keys, matched, current_owned, active, current_keep, k, v[0], v[-1]))
                if capacity < sizes[k]:
                    raise ValueError("available retirement capacity changed; stopping uploads")
            if rotate:
                require_current_main(api, ref, commit)
            try:
                api.request(f"actions/caches/{cache_id}", method="DELETE")
            except urllib.error.HTTPError as error:
                if error.code != 404:
                    raise
                error.close()
            observe(f"Retired {cache_id} ({('inactive ref', 'old generation', 'non-main cache', 'restored main replacement', 'incompatible main replacement')[rank]})")
            retired.add(cache_id)
            free += entry["size_in_bytes"]
        if retired:
            free, active = confirm_retirements(api, ref, keys, matched, retired, sizes[k],
                                               sum(sizes[name] for name in admitted), confirmed)
            if rotate and ref == MAIN and primary_exists(active, ref, keys[k]):
                raise ValueError("primary archive appeared after retirement; stopping uploads")
        if rotate:
            require_current_main(api, ref, commit)
        free -= sizes[k]
        admitted[k] = {"key": keys[k], "matched": matched.get(k, ""),
                       "old_ids": [e["id"] for e in active if e["ref"] == ref and e["key"] == keys[k]]}
    observe(f"Cache admission: target={target} repository_bytes={sum(e['size_in_bytes'] for e in entries)} "
            f"reserved_upload_bytes={sizes} admitted={list(admitted)} remaining_bytes={free}")
    return admitted


def save_inputs():
    keys = {k: os.environ[k.upper() + "_KEY"] for k in KINDS
            if k != "standalone" or os.environ.get("STANDALONE_CACHE_ENABLED") == "true"}
    matched = {k: os.environ.get(k.upper() + "_MATCH", "") for k in keys}
    return os.environ["GITHUB_REF"], keys, matched


def saved_entry(entries, ref, base):
    new = [e for e in entries if e["ref"] == ref and e["key"] == base["key"]
           and e["id"] not in base["old_ids"]]
    return new[0] if len(new) == 1 and complete_archive(new[0]) else None


def prepare_save(api, state_path):
    """One upload per main slot; other refs only restore existing caches."""
    if os.environ["GITHUB_REF"] != MAIN:
        return {}
    ref, keys, matched = save_inputs()
    commit = os.environ["GITHUB_SHA"]
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid current commit")
    identity = {"ref": ref, "commit": commit, "keys": keys, "matched": matched}
    if state_path.exists():
        state = json.loads(state_path.read_text())
        if state["identity"] != identity:
            raise ValueError("cache upload state changed")
    else:
        state = {"identity": identity, "attempted": [], "saved": {}, "pending": None}

    def checkpoint():
        state_path.write_text(json.dumps(state), encoding="utf-8")

    # Fail closed if admission was interrupted, or the action warned/failed
    # and no new cache became visible. Never risk a second family in that case.
    if state["pending"] is not None:
        kind, base = state["pending"]
        if base is None or not (current := saved_entry(api.caches(repository_wide=True), ref, base)):
            print("::warning::Cache upload not confirmed; subsequent uploads skipped")
            return {}
        print(f"Cache saved: {kind} id={current['id']}")
        state["saved"][kind] = current["id"]
        state["pending"] = None
        checkpoint()
    # A confirmed replacement now protects its new key, rather than pinning
    # the old restored fallback until the end of all three uploads.
    effective = {k: keys[k] if k in state["saved"] else matched[k] for k in keys}
    pending = [k for k in keys if effective[k] != keys[k] and k not in state["attempted"]]
    if not pending:
        return {}
    require_current_main(api, ref, commit)
    _, _, _, _, active, _ = cache_space(api, ref, keys, effective)
    if not set(state["saved"].values()) <= {e["id"] for e in active}:
        raise ValueError("a previously confirmed cache disappeared; stopping uploads")
    # Cold families first; on main rotate the least recently published family
    # before newer ones, so fixed kind order cannot starve a growing archive.
    newest = {k: max((e["created_at"] for e in active if e["ref"] == ref
                      and family(e["key"]) == family(keys[k])), default="") for k in pending}
    pending.sort(key=lambda k: (bool(effective[k]), newest[k] if ref == MAIN else "", KINDS.index(k)))
    for k in pending:
        state["attempted"].append(k)
        checkpoint()
        started = time.monotonic()
        limit = measurement_limit(api, ref, keys, effective, k)
        print(f"Cache preflight: {k} limit={limit} bytes; {time.monotonic() - started:.3f}s", flush=True)
        if limit < reserved_upload_bytes(0):
            print(f"Cache measurement: {k} cannot fit; skipped without compression", flush=True)
            continue
        started = time.monotonic()
        size = upload_bytes(os.environ[k.upper() + "_PATHS"], limit)
        elapsed = time.monotonic() - started
        if size is None:
            print(f"Cache measurement: {k} exceeds preflight capacity; skipped ({elapsed:.3f}s)", flush=True)
            continue
        print(f"Cache measurement: {k} reserved={size} bytes; {elapsed:.3f}s", flush=True)
        # Persist the in-flight marker before any DELETE. If interrupted, the
        # next slot cannot assume the family still has its old fallback.
        state["pending"] = [k, None]
        checkpoint()
        started = time.monotonic()
        result = admission(api, ref, keys, {k: size}, effective, rotate=True,
                           confirmed=state["saved"].values(), commit=commit)
        print(f"Cache final admission: {time.monotonic() - started:.3f}s", flush=True)
        state["pending"] = [k, result[k]] if k in result else None
        checkpoint()
        if result:
            return result
    return {}


def totals(entries):
    return {"count": len(entries), "bytes": sum(e["size_in_bytes"] for e in entries),
            "entries": entries}


def prune_candidates(entries, ref, save_bases, closed_refs, keep=2):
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
    for base in save_bases:
        key = base["key"]
        candidates = groups.get(family(key), ())
        # The save action can warn and still succeed. Require one newly visible
        # ID, and never use an archive of a different server-side version as proof.
        if not (current := saved_entry(candidates, ref, base)):
            continue
        others = sorted((e for e in candidates if e["id"] != current["id"]
                         and e.get("version") == current["version"]),
                        key=lambda e: (e["created_at"], e["id"]), reverse=True)
        for entry in others[keep - 1:]:
            if entry["key"] != base["matched"]:
                deletions[entry["id"]] = "generation limit"
    return deletions


def maintain(api, ref, protected, write, observe=lambda event: None, excluded=(), save_bases=()):
    # Every writer owns only its OS/CPU families, including closed PR cleanup.
    scope = {family(key) for key in protected} - {None}
    if ref != MAIN or len({kind[:2] for kind in scope}) != 1:
        write = False

    def scoped_caches():
        entries = [e for e in api.caches() if not (family(e["key"]) and family(e["key"])[2] in excluded)]
        if scope:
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
    bases = [b for b in save_bases if b["key"] in protected]
    plan = prune_candidates(before, ref, bases, closed) if write else {}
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
    prepare = sub.add_parser("prepare-save")
    prepare.add_argument("--state", type=Path, required=True)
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
        generation = publication_generation(args.root, args.commit)
        if args.os == "linux":
            if not args.image:
                parser.error("Linux keys require --image")
            result = identities(args.root, args.arch, args.image, generation)
        else:
            result = native_identities(args.root, args.os, args.arch,
                                       args.environment or "", generation)
        for key, value in result.items():
            print(f"{key}={value}")
    elif args.command == "prepare-save":
        try:
            admitted = prepare_save(GitHub(os.environ["GITHUB_REPOSITORY"]), args.state)
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
                for k, base in admitted.items():
                    print(f"{k}={json.dumps(base)}", file=output)
                    print(f"kind={k}\nkey={base['key']}", file=output)
                    paths = os.environ[k.upper() + "_PATHS"].rstrip("\r\n")
                    print(f"paths<<XBN_CACHE_PATHS\n{paths}\nXBN_CACHE_PATHS", file=output)
        except (OSError, IncompleteRead, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
            message = ": ".join([*getattr(error, "__notes__", ()), str(error)])
            print(f"::warning::Cache saves skipped: {message}", file=sys.stderr)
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
                              excluded=args.exclude, save_bases=[json.loads(value) for k in KINDS
                                  if (value := os.environ.get(k.upper() + "_SAVE_BASE"))])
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
