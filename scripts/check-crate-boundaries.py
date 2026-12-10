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

Registered packages:

* `proofread-comparison` - the comparison foundation: no GPUI, script runtime,
  Git library or HTTP client, so the built-in text diff stays cheap to build.
* `proofread-review-id` - review identity alone: no GPUI, script runtime, Git
  library or HTTP client, so the layers keyed by a review stay cheap and the
  identity has exactly one owner.
* `proofread-review-discussion` - the shared threads a forge holds on a review,
  where each sits on a comparison, and the conversation around them: no GPUI,
  script runtime, Git library or HTTP client, and not the review model
  (`proofread-review`). It reads comparisons from `proofread-comparison` and
  the review's identity from `proofread-review-id`, so a card or a provider's
  answer can hold a thread without linking drafts.
* The leaf rules (`leaf_rule`) of the three crates above link no other workspace
  crate than the foundations they name (`workspace_only`): the comparison
  foundation and review identity link none, the discussion links those two.
* `proofread-review-files` - the names of a review's files in a directory, from
  `proofread-review-id` alone: a per-review store can name its files without
  linking drafts or the review model.
* `proofread-atomic-file` - atomic replacement and bounded reads alone, so every store can share
  one implementation without depending on another store's document.
* `proofread-workspace-store` - the workspace document and its load/save. Path
  resolution stays in composition: it may not link `proofread-extensions`, the
  window, coverage or the review model (`proofread-review`); the branch
  comparison mode it saves comes from `proofread-comparison`.
* `proofread-review-store` - the private drafts with
  their sidecars, the reviewer's marks (through `proofread-coverage`, the
  pure model) and the publication history, in a directory composition hands down. It may not link
  `proofread-extensions`, the window, or the workspace document: a review's
  files are found by its key, not through the workspace.
* `proofread-review-index` - the record of each review in progress (how to
  open it again) and the reviews older drafts and marks name, in directories
  composition hands down. It embeds the workspace document's review, so it is
  its own owner rather than part of the review store; it reads drafts and
  marks as plain keys and revisions and may not link the review store, the
  review model (`proofread-review`), `proofread-extensions` or the window.
* `proofread-repository-session` - which local read is current and the one
  checkout command's settlement, decided from explicit inputs over the
  adapter's types as parameters. It may not reach GPUI, a Git library or the
  local Git adapter itself, the extension host or the window: the session
  decides, and the window's capability does the reads and the write.
* `proofread-git` - the local Git adapter: it owns the Git library, so that is
  allowed, but it reads and writes the shared comparison values of
  `proofread-comparison` (the branch comparison, its commits and pinned
  revisions included) and may not link the review model (`proofread-review`),
  the extension host, the window or the account store.
* `proofread-remote-protocol`, `proofread-remote`, `proofread-remote-client` -
  the helper that runs the local Git adapter's reads on another host, the
  messages it exchanges with the app, and the app's side of the connection
  (the `REMOTE_RULE`). They link `proofread-git` and so the Git library, but
  may not reach GPUI, the script runtime, an HTTP client, the review model
  (`proofread-review`), the extension host, the window or the account store:
  a read carried over ssh cannot gain a view, a script, a network request or
  a token.
* `proofread-theme`, `proofread-clock` - UI leaves (the `UI_RULE`). They draw
  with `gpui-kit` and its closure (which carries the HTTP client the Kit's asset
  loader uses) but may not reach the shell, the script runtime, Git, the
  window, the extension host, the forge protocol, any store, or the account
  store that holds the tokens (`proofread-forge-transport`): a look or a clock
  cannot gain data or capabilities. `proofread-clock` links `gpui-kit` only for the `Global`
  trait and `App`, and `jiff` only for the reviewer's local date.
* `proofread-keys` - the key the interface shows for an action, read from the
  live keymap (the `KEYS_RULE`): the UI rule, and no other `proofread-*` crate
  at all. It reads only the keymap; it declares no action, key context or
  binding, and a key cap needs no review data.
* `proofread-ui-discussion` - a forge thread's card, its conversation and the
  reply field under it (the `DISCUSSION_RULE`): the UI rule, and not the forge
  protocol either. It draws threads `proofread-review-discussion` holds and
  reports intents; reading a provider's answers, the reply records and posting
  stay with the window and the host. It may not link the review model
  (`proofread-review`) and must draw with `proofread-review-discussion`'s
  threads, `proofread-keys`' key caps and `proofread-theme`.
* `proofread-ui-findings` - a finding's card in the diff, the words a finding
  is told in and where it stands (the `FINDINGS_RULE`): the UI rule, and not
  the forge protocol, the local Git adapter or the diff reader either. It
  draws findings the review model already holds and the stands and plugin
  offers the window hands it, and reports intents; the draft, its store,
  publishing and running a plugin's action stay with the window. The reader
  may draw cards, never the reverse. It must draw with `proofread-review`'s
  findings, `proofread-keys`' key caps and `proofread-theme`.
* `proofread-ui-reader` - the review reader: the detail pane's entity
  (`ReviewDetail`), with the diff, the changed-file list, the coverage marks and
  the composer it draws (the `READER_RULE`): the UI rule, and not the forge
  protocol, the local Git adapter, the built-in text diff or the sample review
  either. The window creates the entity, pushes it inputs and applies the
  intents it reports. It prepares a comparison through the tools the window
  hands it, so the tools a build registers and where a comparison comes from
  stay with the window. It must read `proofread-comparison`'s comparisons and
  sides and draw with `proofread-theme`. It holds the review model's findings
  and names them in what it asks for, and draws finding cards through
  `proofread-ui-findings` and thread cards through `proofread-ui-discussion`, so
  it must link `proofread-review` and both card crates. It holds the coverage
  marks, the total and the view the file list and the header draw, so it links
  `proofread-coverage` (the mark's `Difference`, the mode and the per-source
  counts are that crate's own types) and `proofread-review-id` (the `ReviewKey`
  the view names). It draws key caps with `proofread-keys`.
* `proofread-ui-repositories` - the history pane (the `UI_GIT_RULE`): the UI
  rule, except that it draws the local Git adapter's own records
  (`HistoryEntry`, `CommitRef`, `RefKind`) rather than a copy of them, so it
  links `proofread-git` and through it the Git library. It must still draw
  with `proofread-theme`, and may not reach the shell, the script runtime, the
  window, the extension host, the forge protocol, any store or the account
  store.
* `proofread-coverage` - the pure coverage model. It names a review with
  `proofread-review-id` and takes changed files from `proofread-comparison`; it
  may not reach the review model (a coverage edit must not rebuild it, and a
  review must not depend back on coverage and form a cycle) nor the window's
  composition.
* `proofread-forge-protocol` - a forge provider's answers read as plain data
  against the request they answer. It may not reach GPUI, the script runtime,
  Git or an HTTP client (a URL parser is fine), nor the extension host, the
  account store (`proofread-forge-transport`) or the window: an answer read
  there cannot gain an account, the network or a view.
* `proofread-forge-transport` - the connected accounts' tokens and the
  requests the host makes with them (the `TRANSPORT_RULE`). It links the HTTP
  client and must take its requests and responses from
  `proofread-forge-protocol` (so the edge runs transport to protocol, never
  back), but it may not reach any `gpui*` package other than its own HTTP client
  `gpui-pre-reqwest` (which the rule's `allowed` list exempts from the `gpui*`
  family), the shell, the script runtime, Git, the extension host or the
  window: the code that holds a token can neither run a script nor draw.
* `proofread-review` - the review contracts. They own review data, not the
  coverage record or the window: reaching `proofread-coverage` would rebuild
  the review model whenever coverage changed and would make the coverage edit
  measure no real split.
* `proofread-github-standin` - the stand-in GitHub, for development only: the
  integration tests' local server and a binary a session points the app at
  (the `STANDIN_RULE`). It speaks GitHub's REST API as plain HTTP and JSON, so
  it may not reach GPUI, the script runtime, Git, an HTTP client or any
  `proofread-*` crate: neither the app, the window and its UI crates, nor the
  account store that holds the tokens. It stands where the network is, outside
  the app, and the app's tests link it as a dev-dependency only.
* `proofread-text-diff` - the built-in tool reaches review data through
  `proofread-comparison` only; depending on `proofread-review` again would make
  the tracer's split meaningless and pull the whole review model into the tool,
  and depending back on `proofread` would give a feature the window's own
  composition. It may not reach `proofread-coverage` either: the diff knows
  comparison values, not review progress.

The token holder, `proofread-forge-transport`, is kept out of every other layer
by two things: each rule above forbids it (the `TOKEN_HOLDER`), and
`check_token_holder` fails any workspace member, registered, unguarded or new,
that reaches it unless it is `proofread-extensions` (which makes the requests) or
the window and app that link the host (`TOKEN_HOLDER_LINKERS`).

The dev-only crates (`DEV_ONLY`, the stand-in GitHub) never ship:
`check_dev_only` fails any workspace member that reaches one over normal
edges. A test links one as a dev-dependency.

The guard is closed-world: every workspace member must either be registered in
`RULES` or be named in `UNGUARDED`, the members deliberately left without a
rule (the window, the app, and the adapters that may reach anything). A new
member that is neither fails the check, as does an `UNGUARDED` name that is no
longer a member. Extend `RULES` as each boundary lands, and give the new
package a real rule.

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

# Packages whose presence in a registered package's normal closure means GPUI,
# the script runtime, Git objects or an HTTP client was pulled into a layer that
# must not have it. A URL or HTTP parser is fine (`url`, `http`, `httparse`);
# these are the adapters and their real published names. GPUI arrives under
# several package names (`gpui-base`, `gpui-shell`, `gpui-kit`, `gpui-pre`,
# `gpui-pre-http-client`, `gpui-pre-reqwest`), so it and the script runtime are
# matched as families to cover the alternatives as they are added.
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

# Crates for development only: a test links one as a dev-dependency, and no
# member reaches one over normal edges, so none ships in the app.
# `check_dev_only` enforces it for every member, registered or not.
DEV_ONLY = frozenset({"proofread-github-standin"})

# Window composition: feature crates point at their narrow inputs, never back
# at the crate that composes the window.
WINDOW_COMPOSITION = frozenset({"proofread"})

# The crate that holds the connected accounts' tokens and attaches them to a
# request. Its account store and its exchange are public, so any crate that links
# it can read a token or make an authenticated request.
TOKEN_HOLDER = frozenset({"proofread-forge-transport"})

# The only workspace members that may reach the token holder, directly or
# through another crate: the extension host that makes the requests, and the
# window and app that link the host. `check_token_holder` enforces it for every
# member, registered or not.
TOKEN_HOLDER_LINKERS = frozenset(
    {"proofread", "proofread-app", "proofread-extensions", "proofread-forge-transport"}
)

# A UI crate draws with `gpui-kit` and its resolved closure (so `gpui*`, and the
# HTTP client the Kit's asset loader pulls, are allowed), but it never owns the
# shell, the script runtime, Git, the window's composition, the extension host
# or a store, the forge protocol, or the account store that holds the tokens: it
# takes narrow inputs and emits intents.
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
# (and so `git2`) instead of copying them; every other edge the UI rule forbids
# stays forbidden, and the look still comes from `proofread-theme`.
UI_GIT_RULE = {
    "forbidden": UI_RULE["forbidden"] - {"git2", "libgit2*"},
    "required": frozenset({"proofread-git", "proofread-theme"}),
}

# The keys the interface shows are read from the live keymap alone: the UI rule,
# and no other Proofread crate, so the reading never learns review data.
KEYS_RULE = {"forbidden": UI_RULE["forbidden"] | {"proofread-*"}}

# A thread card draws the shared threads of `proofread-review-discussion` and
# reports intents: the UI rule (which already keeps out the forge protocol,
# since reading a provider's answers is the host's job) and not the review
# model, so a card can never parse or hold what a provider sent.
DISCUSSION_RULE = {
    "forbidden": UI_RULE["forbidden"] | {"proofread-review"},
    "required": frozenset(
        {"proofread-keys", "proofread-review-discussion", "proofread-theme"}
    ),
}

# The reader is the detail pane's entity: it prepares the comparison it is
# handed through the tools it is handed, and draws the findings, threads and
# composer placed in it. The UI rule, and not the forge protocol, the local Git
# adapter, the built-in tool or the sample, so which tools exist and where a
# comparison comes from stay the window's to choose. It holds the review
# model's findings, names a finding and a composer's place in what it asks for,
# and draws finding cards through `proofread-ui-findings`, whose own rule
# requires the review model, so `proofread-review` is not forbidden here; nor
# is `proofread-coverage`, whose types the coverage marks it draws are made of.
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

# A finding's card draws the review model's findings and the stands and offers
# it is handed, and reports intents: the UI rule, and not the forge protocol,
# the local Git adapter or the diff reader, so a card can never read what a
# provider sent or a repository holds, and the reader may draw cards but a card
# never the reader.
FINDINGS_RULE = {
    "forbidden": UI_RULE["forbidden"]
    | {"proofread-git", "proofread-ui-reader"},
    "required": frozenset({"proofread-keys", "proofread-review", "proofread-theme"}),
}

# The forge transport holds the account tokens and makes the host's requests
# with them. Its HTTP client is published beside GPUI as `gpui-pre-reqwest`,
# whose own closure reaches no other `gpui*` package; so the whole `gpui*`
# family (the drawing and platform packages, the Kit and its components) is
# forbidden except that one name, which the rule `allowed` list exempts. The
# script runtime is forbidden by the shell and the `quickjs*` family. Neither the
# extension host that runs plugins nor the window may be reached, nor Git.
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
    "allowed": frozenset({"gpui-pre-reqwest"}),
    "required": frozenset({"proofread-forge-protocol"}),
}

# The local Git adapter owns the Git library, so `HEAVY_PACKAGES` does not apply
# to it, but it speaks the comparison foundation's values and never the review
# model's: a repository read cannot gain drafts, findings or a forge.
GIT_RULE = {
    "forbidden": TOKEN_HOLDER
    | WINDOW_COMPOSITION
    | {"proofread-extensions", "proofread-review"},
    "required": frozenset({"proofread-comparison"}),
}

# The remote helper, its protocol and the app's side of the connection carry the
# local Git adapter's reads to another host: they reach the Git library through
# the adapter, and nothing else heavy. No drawing, script runtime or HTTP
# client, no review model, extension host, window or token.
REMOTE_RULE = {
    "forbidden": (HEAVY_PACKAGES - {"git2", "libgit2*"})
    | TOKEN_HOLDER
    | WINDOW_COMPOSITION
    | {"proofread-extensions", "proofread-review"},
    "required": frozenset({"proofread-git"}),
}

# The stand-in GitHub stands where the network is: plain HTTP and JSON, and no
# Proofread crate at all (the app, the window, its UI crates and the account
# store included), so a test or a session talks to it only over the wire.
STANDIN_RULE = {
    "forbidden": HEAVY_PACKAGES | TOKEN_HOLDER | WINDOW_COMPOSITION | {"proofread-*"}
}

# Workspace members deliberately without a rule: the window composition, the
# app, and the extension host and sample that may reach anything.
UNGUARDED = frozenset(
    {
        "proofread",
        "proofread-app",
        "proofread-extensions",
        "proofread-sample",
    }
)

# The foundations a leaf crate may build on, and nothing else of the workspace:
# the rule's `workspace_only` names every workspace crate its closure may hold,
# so a crate added later is refused by default instead of needing a new line in
# each leaf's forbidden list. The heavy packages, the token holder and the
# window stay forbidden by name as well.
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
    # The protocol is a leaf among the remote crates; the helper never links
    # the client that talks to it.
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
    """Parse cargo metadata into its resolved graph over normal edges."""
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
    """Every package reachable from `start` over normal edges, excluding it."""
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
    graph: Graph,
    patterns: frozenset[str],
    reached: frozenset[str],
    allowed: frozenset[str] = frozenset(),
) -> list[str]:
    """Labels of reached packages whose real name matches a forbidden pattern.

    A package named in `allowed` is exempt from the patterns: a rule uses it to
    forbid a family but for one member it legitimately links.
    """
    return sorted(
        graph.label(package_id)
        for package_id in reached
        if graph.name(package_id) not in allowed
        and any(fnmatchcase(graph.name(package_id), pattern) for pattern in patterns)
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
    """Every workspace member that reaches a dev-only crate as a normal dependency."""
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
            allowed = rule.get("allowed", frozenset())
            for label in forbidden_labels(graph, patterns, reached, allowed):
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
    """`(package, kind)` or `(alias, package, kind)`; the alias is only a name."""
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
                    # A dependency resolves by package ID: a rename is only a
                    # manifest alias, so the guard judges the real package name.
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
    """The guard's own checks; returns failure messages."""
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
                # The manifest calls the package `fetch`; the real package is
                # what must be judged, and reported.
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
                    ("gpui-pre-http-client", None),
                    ("gpui-pre-reqwest", None),
                    ("quickjs-jit", None),
                    ("quickjs-jit-core", None),
                    ("libgit2-sys", None),
                    ("http", None),
                    ("httparse", None),
                    ("url", None),
                ],
                "foundation": [],
                "gpui-base": [],
                "gpui-pre-http-client": [],
                "gpui-pre-reqwest": [],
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
            "tool: normal dependency on gpui-pre-http-client 0.1.0",
            "tool: normal dependency on gpui-pre-reqwest 0.1.0",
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
    # The history pane must draw with the Git adapter's records and the theme:
    # emptying `UI_GIT_RULE`'s `required` set must fail, so the names are
    # literal and each is left out in turn.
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
    # The Git adapter reads comparison values, never the review model; the names
    # are literal so that dropping one from `GIT_RULE` fails. It must still link
    # the comparison foundation.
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
    # The remote crates reach Git through the adapter and nothing else heavy.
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
    forbidden("proofread-workspace-store", RULES["proofread-workspace-store"], "proofread-review")
    forbidden("proofread-review-index", RULES["proofread-review-index"], "proofread-review")
    forbidden("proofread-ui-discussion", DISCUSSION_RULE, "proofread-forge-protocol")
    forbidden("proofread-ui-discussion", DISCUSSION_RULE, "proofread-review")
    forbidden("proofread-review-discussion", RULES["proofread-review-discussion"], "proofread-review")
    # The three leaf rules link only the workspace crates they name: every other
    # member is planted in turn (the small headless crates by name, so a crate
    # dropped from the list or a rule loosened to a forbidden list fails), and
    # their own foundations pass.
    others = (
        "proofread-atomic-file",
        "proofread-clock",
        "proofread-comparison",
        "proofread-coverage",
        "proofread-extensions",
        "proofread-forge-protocol",
        "proofread-git",
        "proofread-keys",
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
        "proofread-workspace-store",
        "proofread-a-crate-added-later",
    )
    for crate, own in (
        ("proofread-comparison", ()),
        ("proofread-review-id", ()),
        ("proofread-review-discussion", ("proofread-comparison", "proofread-review-id")),
    ):
        if own:
            real_rule(crate, RULES[crate], None, "none")
        for name in others:
            if name != crate and name not in own:
                forbidden(crate, RULES[crate], name)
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
    # No other layer may link the account store that holds the tokens: each
    # registered rule forbids it, and the crates are named here so that dropping
    # `TOKEN_HOLDER` from one rule fails.
    for crate in (
        "proofread-comparison",
        "proofread-review-id",
        "proofread-review-discussion",
        "proofread-review-files",
        "proofread-atomic-file",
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
    # The stand-in GitHub links no Proofread crate and nothing that draws, runs
    # a script, reads Git or makes requests: it is only reached over the wire.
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
        "gpui-pre-reqwest",
        "quickjs-jit",
        "git2",
        "reqwest",
    ):
        forbidden("proofread-github-standin", RULES["proofread-github-standin"], name)
    # Whatever the rules say, only the host and the window and app that link it
    # may reach the token holder: through a direct edge, a middle crate, or a
    # member no rule covers.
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
        path["proofread-forge-transport"] = [("gpui-pre-reqwest", None)]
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
                "proofread-forge-transport": [("gpui-pre-reqwest", None)],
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
    # No member, registered or not, links a dev-only crate as a normal
    # dependency: directly, through a middle crate, or as a new member. A
    # dev-dependency is fine, and the crate itself is not judged.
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
    # The transport links its HTTP client and nothing that draws, runs a script,
    # hosts plugins or reads Git; `TRANSPORT_RULE` is not in the UI loop above,
    # so each family is planted here.
    real_rule("proofread-forge-transport", RULES["proofread-forge-transport"], None, "none")
    real_rule(
        "proofread-forge-transport", RULES["proofread-forge-transport"], "gpui-pre-reqwest", "none"
    )
    for name in (
        "gpui",
        "gpui-base",
        "gpui-component",
        "gpui-fast",
        "gpui-fps",
        "gpui-kit",
        "gpui-pre",
        "gpui-pre-http-client",
        "gpui-pre-linux",
        "gpui-pre-platform",
        "gpui-pre-refineable",
        "gpui-pre-util",
        "gpui-pre-wgpu",
        "gpui-shell",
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
                "proofread-forge-transport": [("gpui-pre-reqwest", None)],
                "gpui-pre-reqwest": [],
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
