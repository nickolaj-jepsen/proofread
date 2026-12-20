#!/usr/bin/env python3
"""Helpers for the justfile recipes: workspace facts and the build directory size warning."""

import hashlib
import json
import os
import subprocess
import sys
import time
from pathlib import Path

# The small crates that link GPUI. Selected alone with `-p` they resolve other GPUI
# features than the workspace does and rebuild the GPUI stack, so recipes select the
# whole workspace and filter to them.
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
        # Arguments for `cargo test --doc` that select one crate's doctests: nothing when
        # the crate has no library target. A small GPUI crate selects the whole workspace
        # (the other crates have no doctests worth the wait), as `scope` does for nextest.
        crate = sys.argv[2]
        meta = metadata()
        if crate not in members(meta):
            sys.exit(f"no workspace crate named {crate}")
        package = next(p for p in meta["packages"] if p["name"] == crate)
        kinds = {k for t in package["targets"] for k in t["kind"]}
        if not kinds & {"lib", "rlib", "dylib", "proc-macro"}:
            pass
        elif crate in SMALL_GPUI:
            print("--workspace")
        else:
            print("-p", crate)
    elif command == "scope" and len(sys.argv) == 3:
        crate = sys.argv[2]
        if crate not in members(metadata()):
            sys.exit(f"no workspace crate named {crate}")
        print("small" if crate in SMALL_GPUI else "own")
    else:
        sys.exit("usage: dev-recipes.py warn | prune | scope <crate> | doc-scope <crate>")


if __name__ == "__main__":
    main()
