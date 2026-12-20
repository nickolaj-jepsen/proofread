#!/usr/bin/env python3
"""Helpers for the justfile recipes: workspace facts and the build directory size warning."""

import hashlib
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

# The small crates that link GPUI. Selected alone with `-p` they resolve other GPUI
# features than the workspace does (missing `inspector`/`profiler` from `gpui-shell`/
# `gpui-fps`, and `cc/parallel` from `libgit2-sys`) and rebuild the GPUI stack. Pairing
# them with `-p proofread-extensions -p proofread-git` unifies all features without
# compiling `proofread` or the integration test binaries.
SMALL_GPUI = {
    "proofread-theme",
    "proofread-clock",
    "proofread-keys",
    "proofread-ui-discussion",
    "proofread-ui-findings",
    "proofread-ui-reader",
    "proofread-ui-repositories",
    "proofread-ui-text",
}

_DOC_LINE_RE = re.compile(r"^\s*(?:///|//!)(.*)$")
_RUST_FENCE_TOKENS = frozenset(
    {"rust", "rs", "no_run", "compile_fail", "should_panic", "standalone_crate", "test_harness", "allow_fail"}
)


def _is_rust_fence_info(info: str) -> bool:
    tokens = [t for t in re.split(r"[\s,]+", info.strip().lower()) if t]
    if "ignore" in tokens:
        return False
    if not tokens:
        return True
    return any(t in _RUST_FENCE_TOKENS or re.fullmatch(r"edition\d{4}", t) for t in tokens)


def has_rust_doctests(src_dir: Path) -> bool:
    if not src_dir.is_dir():
        return False
    for path in src_dir.rglob("*.rs"):
        try:
            text = path.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        if "```" not in text:
            continue
        in_fence = False
        for line in text.splitlines():
            m = _DOC_LINE_RE.match(line)
            if not m:
                in_fence = False
                continue
            body = m.group(1).lstrip()
            if body.startswith("```"):
                if not in_fence:
                    if _is_rust_fence_info(body[3:]):
                        return True
                    in_fence = True
                else:
                    in_fence = False
    return False


def metadata():
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    line = next((l for l in out.splitlines() if l.startswith("{")), None)
    if line is None:
        raise RuntimeError("cargo metadata printed no JSON")
    return json.loads(line)


def members(meta):
    ids = set(meta["workspace_members"])
    return sorted(p["name"] for p in meta["packages"] if p["id"] in ids)


def _warn_stamp():
    cache = os.environ.get("XDG_CACHE_HOME") or os.path.join(
        os.path.expanduser("~"), ".cache"
    )
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    key = hashlib.sha256(root.encode()).hexdigest()[:12]
    return Path(cache) / "proofread" / f"warn-stamp-{key}"


def warn(force=False):
    try:
        always = os.environ.get("PROOFREAD_CACHE_WARN_ALWAYS") == "1"
        interval = float(os.environ.get("PROOFREAD_CACHE_WARN_INTERVAL", "1800"))
        stamp = _warn_stamp()
        if not force and not always:
            try:
                if time.time() - stamp.stat().st_mtime < interval:
                    return
            except OSError:
                pass
        limit = float(os.environ.get("PROOFREAD_CACHE_WARN_GIB", "12"))
        directory = metadata()["build_directory"]
        used = subprocess.run(
            ["du", "-sk", directory], capture_output=True, text=True
        ).stdout.split()[0]
        try:
            stamp.parent.mkdir(parents=True, exist_ok=True)
            stamp.touch()
        except OSError:
            pass
        gib = int(used) / 1024 / 1024
        if gib > limit:
            print(
                f"warning: the build directory is {gib:.1f} GiB, over the {limit:g} GiB limit "
                f"(PROOFREAD_CACHE_WARN_GIB): {directory}\n"
                "         `just prune` cleans the workspace's own crates and keeps the dependencies.",
                file=sys.stderr,
            )
    except Exception as error:  # a warning must never fail a recipe
        print(f"note: could not measure the build directory: {error}", file=sys.stderr)


def main():
    try:
        run()
    except (RuntimeError, OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit(f"dev-recipes: could not read the workspace: {error}")


def run():
    command = sys.argv[1] if len(sys.argv) > 1 else ""
    if command == "warn":
        warn(force="--force" in sys.argv[2:])
    elif command == "prune":
        names = members(metadata())
        args = [a for n in names for a in ("-p", n)]
        subprocess.run(["cargo", "clean", *args], check=True)
    elif command == "doc-scope" and len(sys.argv) == 3:
        # Arguments for `cargo test --doc` that select doctests only when Rust
        # doctests actually exist in the target crate(s). A small GPUI crate
        # pairs with `-p proofread-extensions -p proofread-git` to match the
        # workspace feature set without rebuilding `gpui`.
        target = sys.argv[2]
        meta = metadata()
        ws_ids = set(meta["workspace_members"])
        if target == "--workspace":
            has_any = any(
                has_rust_doctests(Path(p["manifest_path"]).parent / "src")
                for p in meta["packages"]
                if p["id"] in ws_ids
                and {k for t in p["targets"] for k in t["kind"]}
                & {"lib", "rlib", "dylib", "proc-macro"}
            )
            if has_any:
                print("--workspace")
        else:
            if target not in members(meta):
                sys.exit(f"no workspace crate named {target}")
            package = next(p for p in meta["packages"] if p["name"] == target)
            kinds = {k for t in package["targets"] for k in t["kind"]}
            src_dir = Path(package["manifest_path"]).parent / "src"
            if not (kinds & {"lib", "rlib", "dylib", "proc-macro"}) or not has_rust_doctests(src_dir):
                pass
            elif target in SMALL_GPUI:
                print("-p", target, "-p", "proofread-extensions", "-p", "proofread-git")
            else:
                print("-p", target)
    elif command == "scope" and len(sys.argv) == 3:
        crate = sys.argv[2]
        if crate not in members(metadata()):
            sys.exit(f"no workspace crate named {crate}")
        print("small" if crate in SMALL_GPUI else "own")
    elif command == "test-target" and len(sys.argv) == 3:
        module = sys.argv[2]
        if not re.fullmatch(r"[a-z0-9_]+", module):
            sys.exit(f"not a module name: {module}")
        tests_dir = Path(__file__).resolve().parent.parent / "crates" / "proofread" / "tests"
        pattern = re.compile(rf"^\s*mod\s+{re.escape(module)}\s*;", re.M)
        matches = [
            entry.stem
            for entry in sorted(tests_dir.glob("integration_*.rs"))
            if pattern.search(entry.read_text(encoding="utf-8"))
        ]
        if len(matches) != 1:
            sys.exit(f"expected exactly one integration target for {module}, found {matches}")
        print(matches[0])
    else:
        sys.exit("usage: dev-recipes.py warn [--force] | prune | scope <crate> | doc-scope <crate|--workspace> | test-target <module>")


if __name__ == "__main__":
    main()
