#!/usr/bin/env python3
"""Reject crate boundaries that Cargo would otherwise allow.

Proofread's split is only real where the compiler and CI hold it. This guard
walks Cargo's *resolved* dependency graph (`cargo metadata --all-features`) over
normal edges and rejects the edges each registered workspace member may never
take, however indirect or renamed the dependency is. Nodes are walked by
package ID, so two versions of one package are never merged; forbidden packages
are matched by their real package name, never by the alias a manifest gives
them. All workspace features are resolved, so an optional dependency counts
too. Build and dev dependencies are not library edges and are ignored; a crate's
own manifest is never inspected.

The guard is closed-world: every workspace member must either be registered in
`RULES` or be named in `UNGUARDED`, the members deliberately left without a
rule (the window, the app, and the adapters that may reach anything). A new
member that is neither fails the check, as does an `UNGUARDED` name that is no
longer a member.

Run from the checkout root: `python3 scripts/check-crate-boundaries.py`
(`--self-test` checks this guard itself; `just check` runs both).
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from dataclasses import dataclass
from fnmatch import fnmatchcase

# A URL or HTTP parser is fine (`url`, `http`, `httparse`); these are the
# adapters and their real published names.
HEAVY_PACKAGES = frozenset(
    {
        "curl",
        "git2",
        "gpui*",
        "hyper*",
        "isahc",
        "libgit2*",
        "quickjs*",
        "reqwest",
        "surf",
        "ureq",
    }
)

DEV_ONLY = frozenset({"proofread-github-standin"})

WINDOW_COMPOSITION = frozenset({"proofread"})

# The crate that holds the connected accounts' tokens and attaches them to a
# request. Its account store and its exchange are public, so any crate that links
# it can read a token or make an authenticated request.
TOKEN_HOLDER = frozenset({"proofread-forge-transport"})

TOKEN_HOLDER_LINKERS = frozenset(
    {"proofread", "proofread-app", "proofread-extensions", "proofread-forge-transport"}
)

# A UI crate draws with `gpui-kit` and its resolved closure (so `gpui*`, and the
# HTTP client the Kit's asset loader pulls, are allowed).
UI_RULE = {
    "forbidden": frozenset(
        {
            "gpui-shell",
            "git2",
            "libgit2*",
            "quickjs*",
            "proofread-extensions",
            "proofread-forge-protocol",
            "proofread-workspace-store",
            "proofread-review-store",
            "proofread-review-index",
            "proofread-review-files",
            "proofread-atomic-file",
        }
    )
    | TOKEN_HOLDER
    | WINDOW_COMPOSITION
}

# A UI crate that draws the local Git adapter's records links `proofread-git`
# (and so `git2`) instead of copying them.
UI_GIT_RULE = {
    "forbidden": UI_RULE["forbidden"] - {"git2", "libgit2*"},
    "required": frozenset({"proofread-git", "proofread-theme"}),
}

KEYS_RULE = {"forbidden": UI_RULE["forbidden"] | {"proofread-*"}}

# The Markdown field links its editing rules and, of Proofread's own crates, only
# the look and the keys.
TEXT_RULE = {
    "forbidden": UI_RULE["forbidden"],
    "workspace_only": frozenset(
        {"proofread-keys", "proofread-markdown-edit", "proofread-theme"}
    ),
    "required": frozenset({"proofread-markdown-edit"}),
}

DISCUSSION_RULE = {
    "forbidden": UI_RULE["forbidden"] | {"proofread-review"},
    "required": frozenset(
        {"proofread-keys", "proofread-review-discussion", "proofread-theme"}
    ),
}

READER_RULE = {
    "forbidden": UI_RULE["forbidden"]
    | {
        "proofread-git",
        "proofread-text-diff",
        "proofread-sample",
    },
    "required": frozenset(
        {
            "proofread-comparison",
            "proofread-coverage",
            "proofread-keys",
            "proofread-review",
            "proofread-theme",
            "proofread-ui-discussion",
            "proofread-ui-findings",
        }
    ),
}

FINDINGS_RULE = {
    "forbidden": UI_RULE["forbidden"]
    | {"proofread-git", "proofread-ui-reader"},
    "required": frozenset({"proofread-keys", "proofread-review", "proofread-theme"}),
}

# The forge transport holds the account tokens and makes the host's requests
# with them. Its HTTP client is `reqwest`, whose closure reaches no `gpui*`
# package; so the whole `gpui*` family (the drawing and platform packages, the
# Kit and its components) is forbidden.
TRANSPORT_RULE = {
    "forbidden": frozenset(
        {
            "gpui*",
            "quickjs*",
            "git2",
            "libgit2*",
            "proofread-extensions",
            "proofread-git",
        }
    )
    | WINDOW_COMPOSITION,
    "required": frozenset({"proofread-forge-protocol"}),
}

# The local Git adapter owns the Git library, so `HEAVY_PACKAGES` does not apply
# to it.
GIT_RULE = {
    "forbidden": TOKEN_HOLDER
    | WINDOW_COMPOSITION
    | {"proofread-extensions", "proofread-review"},
    "required": frozenset({"proofread-comparison"}),
}

REMOTE_RULE = {
    "forbidden": (HEAVY_PACKAGES - {"git2", "libgit2*"})
    | TOKEN_HOLDER
    | WINDOW_COMPOSITION
    | {"proofread-extensions", "proofread-review"},
    "required": frozenset({"proofread-git", "proofread-language"}),
}

STANDIN_RULE = {
    "forbidden": HEAVY_PACKAGES | TOKEN_HOLDER | WINDOW_COMPOSITION | {"proofread-*"}
}

UNGUARDED = frozenset(
    {
        "proofread",
        "proofread-app",
        "proofread-extensions",
        "proofread-sample",
    }
)

# The rule's `workspace_only` names every workspace crate its closure may hold,
# so a crate added later is refused by default instead of needing a new line in
# each leaf's forbidden list.
def leaf_rule(*foundations: str) -> dict[str, frozenset[str]]:
    rule: dict[str, frozenset[str]] = {
        "forbidden": HEAVY_PACKAGES | TOKEN_HOLDER | WINDOW_COMPOSITION,
        "workspace_only": frozenset(foundations),
    }
    if foundations:
        rule["required"] = frozenset(foundations)
    return rule


RULES: dict[str, dict[str, frozenset[str]]] = {
    "proofread-comparison": leaf_rule(),
    "proofread-review-id": leaf_rule(),
    # The Markdown field's editing rules: text in, an edit out, drawn by nothing.
    "proofread-markdown-edit": leaf_rule(),
    # What starts another program knows nothing of Proofread.
    "proofread-editor": leaf_rule(),
    # It runs in the window and in the helper on another host, so what writes a
    # revision's files is handed to it.
    "proofread-language": leaf_rule(),
    # Names and paths in, yes or no out.
    "proofread-generated": leaf_rule(),
    # A file's bytes or a plugin's answer in, what is to be drawn of it out.
    "proofread-viewer": leaf_rule("proofread-comparison"),
    # What a reviewer typed in, what it finds in a commit's text out.
    "proofread-search": leaf_rule("proofread-generated"),
    "proofread-review-discussion": {
        **leaf_rule("proofread-comparison", "proofread-review-id"),
        "forbidden": HEAVY_PACKAGES | TOKEN_HOLDER | WINDOW_COMPOSITION | {"proofread-review"},
    },
    "proofread-review-files": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {
            "proofread-extensions",
            "proofread-workspace-store",
            "proofread-review-store",
            "proofread-review",
        },
        "required": frozenset({"proofread-review-id"}),
    },
    "proofread-atomic-file": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {"proofread-review", "proofread-workspace-store", "proofread-review-store"},
    },
    "proofread-preferences": leaf_rule(
        "proofread-atomic-file",
        "proofread-comparison",
        "proofread-coverage",
        "proofread-review-id",
    ),
    "proofread-workspace-store": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {"proofread-extensions", "proofread-coverage", "proofread-review"},
        "required": frozenset({"proofread-atomic-file", "proofread-comparison"}),
    },
    "proofread-review-store": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {"proofread-extensions", "proofread-workspace-store"},
        "required": frozenset(
            {
                "proofread-atomic-file",
                "proofread-coverage",
                "proofread-review",
                "proofread-review-files",
            }
        ),
    },
    "proofread-review-index": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {"proofread-extensions", "proofread-review-store", "proofread-review"},
        "required": frozenset(
            {
                "proofread-atomic-file",
                "proofread-comparison",
                "proofread-review-files",
                "proofread-review-id",
                "proofread-workspace-store",
            }
        ),
    },
    "proofread-repository-session": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {"proofread-extensions", "proofread-git"},
    },
    "proofread-git": GIT_RULE,
    "proofread-remote-protocol": {
        **REMOTE_RULE,
        "forbidden": REMOTE_RULE["forbidden"]
        | {"proofread-remote", "proofread-remote-client"},
    },
    "proofread-remote": {
        **REMOTE_RULE,
        "forbidden": REMOTE_RULE["forbidden"] | {"proofread-remote-client"},
    },
    "proofread-remote-client": REMOTE_RULE,
    "proofread-theme": UI_RULE,
    "proofread-clock": UI_RULE,
    "proofread-keys": KEYS_RULE,
    "proofread-ui-discussion": DISCUSSION_RULE,
    "proofread-ui-findings": FINDINGS_RULE,
    "proofread-ui-reader": READER_RULE,
    "proofread-ui-repositories": UI_GIT_RULE,
    "proofread-ui-text": TEXT_RULE,
    "proofread-coverage": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {"proofread-review"},
        "required": frozenset({"proofread-comparison", "proofread-review-id"}),
    },
    "proofread-forge-protocol": {
        "forbidden": HEAVY_PACKAGES | TOKEN_HOLDER | WINDOW_COMPOSITION | {"proofread-extensions"},
    },
    "proofread-forge-transport": TRANSPORT_RULE,
    "proofread-github-standin": STANDIN_RULE,
    "proofread-review": {
        "forbidden": HEAVY_PACKAGES | TOKEN_HOLDER | WINDOW_COMPOSITION | {"proofread-coverage"},
        "required": frozenset({"proofread-comparison", "proofread-review-id"}),
    },
    "proofread-text-diff": {
        "forbidden": HEAVY_PACKAGES
        | TOKEN_HOLDER
        | WINDOW_COMPOSITION
        | {"proofread-review", "proofread-coverage"},
        "required": frozenset({"proofread-comparison"}),
    },
}


class GuardError(Exception):
    """The metadata cannot support the check at all."""


@dataclass(frozen=True)
class Graph:
    """Cargo's normal-edge graph, keyed by package ID so versions stay apart."""

    packages: dict[str, tuple[str, str]]  # package ID -> (name, version)
    edges: dict[str, frozenset[str]]  # package ID -> IDs it reaches directly
    members: frozenset[str]  # package IDs of the workspace members

    def name(self, package_id: str) -> str:
        return self.packages[package_id][0]

    def label(self, package_id: str) -> str:
        name, version = self.packages[package_id]
        return f"{name} {version}"


def normal_edges(metadata: dict) -> Graph:
    packages = metadata.get("packages") or []
    resolve = metadata.get("resolve") or {}
    nodes = resolve.get("nodes") or []
    if not nodes:
        raise GuardError("cargo metadata reported no resolved nodes")
    if not packages:
        raise GuardError("cargo metadata reported no packages")
    details: dict[str, tuple[str, str]] = {}
    for package in packages:
        package_id, name = package.get("id"), package.get("name")
        if not package_id or not name:
            raise GuardError("cargo metadata has a package without an id or name")
        details[package_id] = (name, package.get("version") or "?")
    node_ids = {node.get("id") for node in nodes}
    members = frozenset(metadata.get("workspace_members") or ())
    if not members:
        raise GuardError("cargo metadata reports no workspace members")
    for member in sorted(members):
        if member not in details or member not in node_ids:
            raise GuardError(f"workspace member {member} has no declared package and node")
    edges: dict[str, frozenset[str]] = {}
    for node in nodes:
        package_id = node.get("id")
        if package_id not in details:
            raise GuardError(f"resolved node {package_id} has no declared package")
        reached = set()
        for dep in node.get("deps") or []:
            kinds = dep.get("dep_kinds") or [{}]
            if not any(kind.get("kind") is None for kind in kinds):
                continue  # build or dev dependency: not a library edge
            dep_id = dep.get("pkg")
            if dep_id not in details or dep_id not in node_ids:
                raise GuardError(
                    f"{details[package_id][0]} depends on {dep_id}, "
                    "which has no declared package and node"
                )
            reached.add(dep_id)
        edges[package_id] = frozenset(reached)
    if not any(edges.values()):
        raise GuardError("resolved graph has no normal dependency edges to inspect")
    return Graph(packages=details, edges=edges, members=members)


def closure(graph: Graph, start: str) -> frozenset[str]:
    seen: set[str] = set()
    stack = list(graph.edges.get(start, ()))
    while stack:
        package_id = stack.pop()
        if package_id in seen:
            continue
        seen.add(package_id)
        stack.extend(graph.edges.get(package_id, ()))
    seen.discard(start)
    return frozenset(seen)


def forbidden_labels(
    graph: Graph, patterns: frozenset[str], reached: frozenset[str]
) -> list[str]:
    return sorted(
        graph.label(package_id)
        for package_id in reached
        if any(fnmatchcase(graph.name(package_id), pattern) for pattern in patterns)
    )


def check_token_holder(
    graph: Graph,
    holders: frozenset[str] = TOKEN_HOLDER,
    linkers: frozenset[str] = TOKEN_HOLDER_LINKERS,
) -> list[str]:
    """Every workspace member that reaches a token holder, if it may not.

    This holds for every member, registered, unguarded or new, so no rule has to
    remember to forbid the holder: only the `linkers` may reach it.
    """
    problems: list[str] = []
    for member in sorted(graph.members, key=graph.name):
        if graph.name(member) in linkers:
            continue
        for label in forbidden_labels(graph, holders, closure(graph, member)):
            problems.append(
                f"{graph.name(member)}: normal dependency on {label}, which only "
                f"{', '.join(sorted(linkers))} may reach"
            )
    return problems


def check_dev_only(graph: Graph, dev_only: frozenset[str] = DEV_ONLY) -> list[str]:
    problems: list[str] = []
    for member in sorted(graph.members, key=graph.name):
        if graph.name(member) in dev_only:
            continue
        for label in forbidden_labels(graph, dev_only, closure(graph, member)):
            problems.append(
                f"{graph.name(member)}: normal dependency on {label}, which is for "
                "development only (link it as a dev-dependency)"
            )
    return problems


def violations(
    graph: Graph,
    rules: dict[str, dict[str, frozenset[str]]],
    unguarded: frozenset[str] = frozenset(),
) -> list[str]:
    problems: list[str] = []
    member_names = {graph.name(member) for member in graph.members}
    for name in sorted(member_names - set(rules) - unguarded):
        problems.append(
            f"{name}: workspace member has no rule; register it in RULES "
            "or list it in UNGUARDED"
        )
    for name in sorted(unguarded - member_names):
        problems.append(f"{name}: listed in UNGUARDED but is not a workspace member")
    for package, rule in rules.items():
        starts = sorted(
            member for member in graph.members if graph.name(member) == package
        )
        if not starts:
            problems.append(f"{package}: registered package is not a workspace member")
            continue
        required = {
            name: sorted(member for member in graph.members if graph.name(member) == name)
            for name in rule.get("required", ())
        }
        for name, targets in required.items():
            if not targets:
                problems.append(
                    f"{package}: required package {name} is not a workspace member"
                )
        for start in starts:
            reached = closure(graph, start)
            patterns = rule.get("forbidden", frozenset())
            for label in forbidden_labels(graph, patterns, reached):
                problems.append(f"{package}: normal dependency on {label}")
            for name, targets in required.items():
                if targets and not any(target in reached for target in targets):
                    problems.append(f"{package}: normal dependency on {name} is missing")
            only = rule.get("workspace_only")
            if only is not None:
                for package_id in sorted(reached & graph.members, key=graph.label):
                    if graph.name(package_id) not in only:
                        problems.append(
                            f"{package}: normal dependency on {graph.label(package_id)}, "
                            "a workspace crate it may not link"
                        )
    return list(dict.fromkeys(problems))


def check_cargo_metadata() -> list[str]:
    try:
        result = subprocess.run(
            ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"],
            check=False,
            capture_output=True,
            text=True,
        )
    except FileNotFoundError as error:
        raise GuardError("cargo is not on PATH; run this inside `nix develop`") from error
    if result.returncode != 0:
        raise GuardError(result.stderr.strip() or "cargo metadata failed")
    try:
        metadata = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise GuardError(f"cargo metadata output is not JSON: {error}") from error
    graph = normal_edges(metadata)
    return list(
        dict.fromkeys(
            violations(graph, RULES, UNGUARDED)
            + check_token_holder(graph)
            + check_dev_only(graph)
        )
    )


def _package_name(package: object) -> str:
    return package[0] if isinstance(package, tuple) else package


def _split_dep(entry: tuple) -> tuple[str, object, str | None]:
    if len(entry) == 2:
        package, kind = entry
        return _package_name(package), package, kind
    return entry


def metadata_for(
    edges: dict[object, list[tuple]],
    members: list[object] | None = None,
) -> dict:
    """Synthetic cargo metadata.

    `edges` maps a package to its dependencies, each `(package, edge kind)` or
    `(alias, package, edge kind)`. A package is a name, or a `(name, version)`
    tuple when one name is resolved at more than one version. `members` lists
    the workspace members, all packages by default.
    """
    keys: list[object] = list(edges)
    for deps in edges.values():
        keys.extend(_split_dep(entry)[1] for entry in deps)
    ids: dict[object, str] = {}
    packages = []
    for key in keys:
        if key in ids:
            continue
        name, version = key if isinstance(key, tuple) else (key, "0.1.0")
        package_id = f"path+file:///synthetic/{name}/{version}#{version}"
        ids[key] = package_id
        packages.append({"id": package_id, "name": name, "version": version})
    nodes = [
        {
            "id": ids[key],
            "deps": [
                {
                    "name": alias,
                    "pkg": ids[dep],
                    "dep_kinds": [{"kind": kind, "target": None}],
                }
                for alias, dep, kind in map(_split_dep, deps)
            ],
        }
        for key, deps in ((key, edges.get(key, ())) for key in dict.fromkeys(keys))
    ]
    return {
        "packages": packages,
        "resolve": {"nodes": nodes},
        "workspace_members": [
            ids[key] for key in (list(edges) if members is None else members)
        ],
    }


def self_test() -> list[str]:
    failures: list[str] = []

    def expect(label: str, metadata: dict, wanted, rules=None, unguarded=None) -> None:
        try:
            graph = normal_edges(metadata)
            rules = rules if rules is not None else RULES
            if unguarded is None:  # only the closed-world tests judge membership
                unguarded = frozenset(graph.name(m) for m in graph.members) - set(rules)
            found = violations(graph, rules, unguarded)
        except GuardError as error:
            found = [f"guard error: {error}"]
        if wanted == "none":
            if found:
                failures.append(f"self-test {label}: unexpected {found}")
            return
        wanted = [wanted] if isinstance(wanted, str) else wanted
        for message in wanted:
            if not any(message in problem for problem in found):
                failures.append(f"self-test {label}: expected {message!r}, got {found}")
        for problem in found:
            if not any(message in problem for message in wanted):
                failures.append(f"self-test {label}: unexpected {problem}")

    synthetic = {
        "tool": {"forbidden": HEAVY_PACKAGES, "required": frozenset({"foundation"})},
    }

    expect(
        "indirect forbidden edge",
        metadata_for(
            {
                "tool": [("foundation", None), ("middle", None)],
                "foundation": [],
                "middle": [("reqwest", None)],
            }
        ),
        "tool: normal dependency on reqwest 0.1.0",
        synthetic,
    )
    expect(
        "renamed forbidden dependency",
        metadata_for(
            {
                "tool": [("foundation", None), ("fetch", "reqwest", None)],
                "foundation": [],
                "reqwest": [],
            }
        ),
        "tool: normal dependency on reqwest 0.1.0",
        synthetic,
    )
    expect(
        "innocent package under a forbidden alias",
        metadata_for(
            {
                "tool": [("foundation", None), ("reqwest", "url", None)],
                "foundation": [],
                "url": [],
            }
        ),
        "none",
        synthetic,
    )
    expect(
        "forbidden families and allowed parsers",
        metadata_for(
            {
                "tool": [
                    ("foundation", None),
                    ("gpui-base", None),
                    ("gpui_http_client", None),
                    ("gpui_platform", None),
                    ("quickjs-jit", None),
                    ("quickjs-jit-core", None),
                    ("libgit2-sys", None),
                    ("http", None),
                    ("httparse", None),
                    ("url", None),
                ],
                "foundation": [],
                "gpui-base": [],
                "gpui_http_client": [],
                "gpui_platform": [],
                "quickjs-jit": [],
                "quickjs-jit-core": [],
                "libgit2-sys": [],
                "http": [],
                "httparse": [],
                "url": [],
            }
        ),
        [
            "tool: normal dependency on gpui-base 0.1.0",
            "tool: normal dependency on gpui_http_client 0.1.0",
            "tool: normal dependency on gpui_platform 0.1.0",
            "tool: normal dependency on quickjs-jit 0.1.0",
            "tool: normal dependency on quickjs-jit-core 0.1.0",
            "tool: normal dependency on libgit2-sys 0.1.0",
        ],
        synthetic,
    )
    expect(
        "ignored build and dev edges",
        metadata_for(
            {
                "tool": [
                    ("foundation", None),
                    ("fetch", "reqwest", "dev"),
                    ("git2", "build"),
                ],
                "foundation": [],
                "reqwest": [],
                "git2": [],
            }
        ),
        "none",
        synthetic,
    )
    expect(
        "divergent versions keep their own edges",
        metadata_for(
            {
                "tool": [("foundation", None), (("middle", "2.0.0"), None)],
                "foundation": [],
                ("middle", "1.0.0"): [("reqwest", None)],
                ("middle", "2.0.0"): [],
                "reqwest": [],
            }
        ),
        "none",
        synthetic,
    )
    expect(
        "forbidden edge through the used version",
        metadata_for(
            {
                "tool": [("foundation", None), (("middle", "1.0.0"), None)],
                "foundation": [],
                ("middle", "1.0.0"): [("reqwest", None)],
                ("middle", "2.0.0"): [],
                "reqwest": [],
            }
        ),
        "tool: normal dependency on reqwest 0.1.0",
        synthetic,
    )
    expect(
        "missing registered package",
        metadata_for({"foundation": [("other", None)], "other": []}),
        "tool: registered package is not a workspace member",
        synthetic,
    )
    expect(
        "unregistered workspace member",
        metadata_for({"tool": [("foundation", None)], "foundation": [], "feature": []}),
        "feature: workspace member has no rule",
        synthetic,
        frozenset({"foundation"}),
    )
    expect(
        "stale unguarded name",
        metadata_for({"tool": [("foundation", None)], "foundation": []}),
        "gone: listed in UNGUARDED but is not a workspace member",
        synthetic,
        frozenset({"foundation", "gone"}),
    )
    expect(
        "empty resolved graph",
        metadata_for({}),
        "guard error: cargo metadata reported no resolved nodes",
        synthetic,
    )
    expect(
        "no normal edges",
        metadata_for({"tool": [], "foundation": []}),
        "guard error: resolved graph has no normal dependency edges to inspect",
        synthetic,
    )
    expect(
        "no workspace members",
        metadata_for({"tool": [("foundation", None)], "foundation": []}, members=[]),
        "guard error: cargo metadata reports no workspace members",
        synthetic,
    )
    expect(
        "missing required dependency",
        metadata_for({"tool": [("other", None)], "foundation": [], "other": []}),
        "tool: normal dependency on foundation is missing",
        synthetic,
    )
    expect(
        "required package outside the workspace",
        metadata_for({"tool": [("foundation", None)], "foundation": []}, members=["tool"]),
        "tool: required package foundation is not a workspace member",
        synthetic,
    )
    layered = {
        "model": {
            "forbidden": HEAVY_PACKAGES | WINDOW_COMPOSITION | {"review"},
            "required": frozenset({"foundation", "review-id"}),
        },
        "review": {"forbidden": HEAVY_PACKAGES | WINDOW_COMPOSITION | {"model"}},
    }
    expect(
        "reaching the layer that may not depend back",
        metadata_for(
            {
                "model": [("foundation", None), ("review-id", None), ("review", None)],
                "foundation": [],
                "review-id": [],
                "review": [],
            }
        ),
        "model: normal dependency on review 0.1.0",
        layered,
    )
    expect(
        "the dependency that would close the cycle",
        metadata_for(
            {
                "model": [("foundation", None), ("review-id", None)],
                "foundation": [],
                "review": [("review-id", None), ("model", None)],
                "review-id": [],
            }
        ),
        "review: normal dependency on model 0.1.0",
        layered,
    )
    expect(
        "missing required identity layer",
        metadata_for(
            {
                "model": [("foundation", None)],
                "foundation": [],
                "review-id": [],
                "review": [],
            }
        ),
        "model: normal dependency on review-id is missing",
        layered,
    )
    # The real UI rules, applied to small graphs: a rule that is dropped or
    # loosened in `RULES` must fail here, not only in a synthetic dictionary.
    def real_rule(crate: str, rule: dict, dependency: str | None, wanted) -> None:
        needed = sorted(rule.get("required", ()))
        deps = needed + ([dependency] if dependency else [])
        edges: dict[object, list] = {crate: [(dep, None) for dep in deps]}
        edges.update({dep: [] for dep in deps})
        expect(
            f"{crate} against {dependency or 'its required dependencies'}",
            metadata_for(edges),
            wanted,
            {crate: rule},
        )

    def forbidden(crate: str, rule: dict, dependency: str) -> None:
        real_rule(crate, rule, dependency, f"{crate}: normal dependency on {dependency} 0.1.0")

    for crate, rule in (
        ("proofread-theme", UI_RULE),
        ("proofread-keys", KEYS_RULE),
        ("proofread-ui-discussion", DISCUSSION_RULE),
        ("proofread-ui-findings", FINDINGS_RULE),
        ("proofread-ui-reader", READER_RULE),
        ("proofread-ui-repositories", UI_GIT_RULE),
        ("proofread-ui-text", TEXT_RULE),
    ):
        if rule.get("required"):
            real_rule(crate, rule, None, "none")
        for name in ("gpui-shell", "quickjs-jit", "proofread", "proofread-extensions"):
            forbidden(crate, rule, name)
    # No UI crate may link a store, the forge protocol or the account store (the
    # token holder), named here rather than read from the rule so
    # that dropping one from `UI_RULE` fails.
    for crate, rule in (
        ("proofread-theme", UI_RULE),
        ("proofread-clock", UI_RULE),
        ("proofread-keys", KEYS_RULE),
        ("proofread-ui-discussion", DISCUSSION_RULE),
        ("proofread-ui-findings", FINDINGS_RULE),
        ("proofread-ui-reader", READER_RULE),
        ("proofread-ui-repositories", UI_GIT_RULE),
        ("proofread-ui-text", TEXT_RULE),
    ):
        for name in (
            "proofread-workspace-store",
            "proofread-review-store",
            "proofread-review-index",
            "proofread-review-files",
            "proofread-atomic-file",
            "proofread-forge-protocol",
            "proofread-forge-transport",
        ):
            forbidden(crate, rule, name)
    for missing, kept in (
        ("proofread-git", "proofread-theme"),
        ("proofread-theme", "proofread-git"),
    ):
        expect(
            f"proofread-ui-repositories without {missing}",
            metadata_for({"proofread-ui-repositories": [(kept, None)], kept: [], missing: []}),
            f"proofread-ui-repositories: normal dependency on {missing} is missing",
            {"proofread-ui-repositories": UI_GIT_RULE},
        )
    forbidden("proofread-theme", UI_RULE, "git2")
    forbidden("proofread-theme", UI_RULE, "libgit2-sys")
    real_rule("proofread-ui-repositories", UI_GIT_RULE, "git2", "none")
    real_rule("proofread-ui-repositories", UI_GIT_RULE, "libgit2-sys", "none")
    forbidden("proofread-keys", KEYS_RULE, "proofread-review")
    real_rule("proofread-ui-text", TEXT_RULE, "proofread-theme", "none")
    for name in ("proofread-review", "proofread-ui-discussion", "proofread-ui-reader"):
        forbidden("proofread-ui-text", TEXT_RULE, name)
    expect(
        "proofread-ui-text without proofread-markdown-edit",
        metadata_for(
            {
                "proofread-ui-text": [("proofread-theme", None)],
                "proofread-theme": [],
                "proofread-markdown-edit": [],
            }
        ),
        "proofread-ui-text: normal dependency on proofread-markdown-edit is missing",
        {"proofread-ui-text": TEXT_RULE},
    )
    real_rule("proofread-git", GIT_RULE, None, "none")
    for name in (
        "proofread-review",
        "proofread-extensions",
        "proofread-forge-transport",
        "proofread",
    ):
        forbidden("proofread-git", GIT_RULE, name)
    expect(
        "proofread-git without proofread-comparison",
        metadata_for({"proofread-git": [("git2", None)], "git2": [], "proofread-comparison": []}),
        "proofread-git: normal dependency on proofread-comparison is missing",
        {"proofread-git": GIT_RULE},
    )
    forbidden("proofread-remote-protocol", RULES["proofread-remote-protocol"], "proofread-remote")
    forbidden(
        "proofread-remote-protocol", RULES["proofread-remote-protocol"], "proofread-remote-client"
    )
    forbidden("proofread-remote", RULES["proofread-remote"], "proofread-remote-client")
    for crate in ("proofread-remote-protocol", "proofread-remote", "proofread-remote-client"):
        real_rule(crate, RULES[crate], "git2", "none")
        for name in (
            "gpui-kit",
            "quickjs-jit",
            "reqwest",
            "proofread",
            "proofread-extensions",
            "proofread-forge-transport",
            "proofread-review",
        ):
            forbidden(crate, RULES[crate], name)
        for missing, kept in (
            ("proofread-git", "proofread-language"),
            ("proofread-language", "proofread-git"),
        ):
            expect(
                f"{crate} without {missing}",
                metadata_for({crate: [(kept, None)], kept: [], missing: []}),
                f"{crate}: normal dependency on {missing} is missing",
                {crate: RULES[crate]},
            )
    forbidden("proofread-workspace-store", RULES["proofread-workspace-store"], "proofread-review")
    forbidden("proofread-review-index", RULES["proofread-review-index"], "proofread-review")
    forbidden("proofread-ui-discussion", DISCUSSION_RULE, "proofread-forge-protocol")
    forbidden("proofread-ui-discussion", DISCUSSION_RULE, "proofread-review")
    forbidden("proofread-review-discussion", RULES["proofread-review-discussion"], "proofread-review")
    others = (
        "proofread-atomic-file",
        "proofread-clock",
        "proofread-comparison",
        "proofread-coverage",
        "proofread-extensions",
        "proofread-forge-protocol",
        "proofread-git",
        "proofread-keys",
        "proofread-markdown-edit",
        "proofread-preferences",
        "proofread-repository-session",
        "proofread-review",
        "proofread-review-discussion",
        "proofread-review-files",
        "proofread-review-id",
        "proofread-review-index",
        "proofread-review-store",
        "proofread-sample",
        "proofread-text-diff",
        "proofread-theme",
        "proofread-ui-reader",
        "proofread-ui-text",
        "proofread-workspace-store",
        "proofread-a-crate-added-later",
    )
    for crate, own in (
        ("proofread-comparison", ()),
        ("proofread-review-id", ()),
        ("proofread-markdown-edit", ()),
        ("proofread-review-discussion", ("proofread-comparison", "proofread-review-id")),
    ):
        if own:
            real_rule(crate, RULES[crate], None, "none")
        for name in others:
            if name != crate and name not in own:
                forbidden(crate, RULES[crate], name)
    for name in ("gpui-kit", "gpui-base", "gpui"):
        forbidden("proofread-markdown-edit", RULES["proofread-markdown-edit"], name)
    expect(
        "a leaf rule's own foundations only",
        metadata_for(
            {
                "leaf": [("base", None), ("other", None)],
                "base": [],
                "other": [],
            }
        ),
        "leaf: normal dependency on other 0.1.0",
        {"leaf": leaf_rule("base")},
    )
    for name in (
        "proofread-forge-protocol",
        "proofread-git",
        "proofread-text-diff",
        "proofread-sample",
    ):
        forbidden("proofread-ui-reader", READER_RULE, name)
    for name in ("proofread-forge-protocol", "proofread-git", "proofread-ui-reader"):
        forbidden("proofread-ui-findings", FINDINGS_RULE, name)
    for crate in (
        "proofread-comparison",
        "proofread-review-id",
        "proofread-markdown-edit",
        "proofread-review-discussion",
        "proofread-review-files",
        "proofread-atomic-file",
        "proofread-preferences",
        "proofread-workspace-store",
        "proofread-review-store",
        "proofread-review-index",
        "proofread-repository-session",
        "proofread-coverage",
        "proofread-forge-protocol",
        "proofread-review",
        "proofread-text-diff",
        "proofread-github-standin",
        "proofread-remote-protocol",
        "proofread-remote",
        "proofread-remote-client",
    ):
        forbidden(crate, RULES[crate], "proofread-forge-transport")
    real_rule("proofread-github-standin", RULES["proofread-github-standin"], "serde_json", "none")
    for name in (
        "proofread",
        "proofread-app",
        "proofread-extensions",
        "proofread-forge-protocol",
        "proofread-review",
        "proofread-theme",
        "proofread-ui-reader",
        "gpui-kit",
        "quickjs-jit",
        "git2",
        "reqwest",
    ):
        forbidden("proofread-github-standin", RULES["proofread-github-standin"], name)
    def token_edges(edges: dict) -> list[str]:
        graph = normal_edges(metadata_for(edges))
        return check_token_holder(graph)

    for crate, middle in (
        ("proofread-git", None),
        ("proofread-sample", "proofread-forge-protocol"),
        ("proofread-theme", "proofread-ui-findings"),
        ("proofread-new-member", None),
    ):
        path = {crate: [(middle or "proofread-forge-transport", None)]}
        if middle:
            path[middle] = [("proofread-forge-transport", None)]
        path["proofread-forge-transport"] = [("reqwest", None)]
        found = token_edges(path)
        if not any(
            f"{crate}: normal dependency on proofread-forge-transport 0.1.0" in problem
            for problem in found
        ):
            failures.append(f"self-test token holder reached by {crate}: got {found}")
    for crate in ("proofread-extensions", "proofread", "proofread-app"):
        found = token_edges(
            {
                crate: [("proofread-forge-transport", None)],
                "proofread-forge-transport": [("reqwest", None)],
            }
        )
        if found:
            failures.append(f"self-test token holder linked by {crate}: unexpected {found}")
    if check_token_holder(
        normal_edges(metadata_for({"tool": [("holder", None)], "holder": []})),
        frozenset({"holder"}),
        frozenset({"holder"}),
    ) != ["tool: normal dependency on holder 0.1.0, which only holder may reach"]:
        failures.append("self-test token holder: the holder and linkers are parameters")
    for crate, middle in (
        ("proofread-app", None),
        ("proofread", "proofread-extensions"),
        ("proofread-new-member", None),
    ):
        path = {crate: [(middle or "proofread-github-standin", None)]}
        if middle:
            path[middle] = [("proofread-github-standin", None)]
        path["proofread-github-standin"] = [("serde_json", None)]
        found = check_dev_only(normal_edges(metadata_for(path)))
        if found != [
            f"{name}: normal dependency on proofread-github-standin 0.1.0, which is for "
            "development only (link it as a dev-dependency)"
            for name in sorted([crate] + ([middle] if middle else []))
        ]:
            failures.append(f"self-test dev-only crate reached by {crate}: got {found}")
    found = check_dev_only(
        normal_edges(
            metadata_for(
                {
                    "proofread": [("proofread-github-standin", "dev"), ("serde_json", None)],
                    "proofread-github-standin": [("serde_json", None)],
                }
            )
        )
    )
    if found:
        failures.append(f"self-test dev-only crate as a dev-dependency: unexpected {found}")
    real_rule("proofread-forge-transport", RULES["proofread-forge-transport"], None, "none")
    real_rule("proofread-forge-transport", RULES["proofread-forge-transport"], "reqwest", "none")
    for name in (
        "gpui",
        "gpui-base",
        "gpui-component",
        "gpui-fast",
        "gpui-fps",
        "gpui-kit",
        "gpui-shell",
        "gpui_http_client",
        "gpui_platform",
        "gpui_platform_linux",
        "gpui_refineable",
        "gpui_renderer_wgpu",
        "gpui_util",
        "quickjs-jit",
        "quickjs-jit-runtime",
        "git2",
        "libgit2-sys",
        "proofread",
        "proofread-extensions",
        "proofread-git",
    ):
        forbidden("proofread-forge-transport", RULES["proofread-forge-transport"], name)
    expect(
        "proofread-forge-transport without the forge protocol",
        metadata_for(
            {
                "proofread-forge-transport": [("reqwest", None)],
                "reqwest": [],
                "proofread-forge-protocol": [],
            }
        ),
        "proofread-forge-transport: normal dependency on proofread-forge-protocol is missing",
        {"proofread-forge-transport": RULES["proofread-forge-transport"]},
    )
    broken = metadata_for({"tool": [("foundation", None)], "foundation": []})
    broken["packages"] = [package for package in broken["packages"] if package["name"] == "tool"]
    expect("undeclared resolved package", broken, "guard error:", synthetic)
    expect(
        "clean graph",
        metadata_for({"tool": [("foundation", None)], "foundation": []}),
        "none",
        synthetic,
    )
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Check the guard's own detection against synthetic metadata.",
    )
    arguments = parser.parse_args()
    if arguments.self_test:
        failures = self_test()
        for failure in failures:
            print(failure, file=sys.stderr)
        if failures:
            return 1
        print("crate-boundary guard: self-test passed")
        return 0
    try:
        problems = check_cargo_metadata()
    except GuardError as error:
        print(f"crate-boundary guard: {error}", file=sys.stderr)
        return 1
    for problem in problems:
        print(f"crate-boundary guard: {problem}", file=sys.stderr)
    if problems:
        return 1
    print(
        "crate-boundary guard: "
        + ", ".join(sorted(RULES))
        + " hold their normal dependency boundaries"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
