# Handoff formats

**Purpose.** A handoff is a self-contained document for someone (or something) else to act on: the reviewer's **selected** findings with their place, the review's identity and exact revisions, and the outcome they ask for. The format decides how that is written. The bundled Markdown formatter is a handoff format like any other, and several formats may be loaded at once (the Finish review panel offers **Change format** when there are several).

**Registration and element.**

```js
import { HandoffFormatter } from "proofread-native";
import { register_handoff_format } from "proofread";

this.token = register_handoff_format("markdown", "Markdown", "text/markdown");
// in render():
new HandoffFormatter("markdown", this.token, this.format);
```

`register_handoff_format(id, title, mediaType)` returns the load token. `id` is at most 64 characters, `title` at most 64, `mediaType` at most 100 and must be `text/...`. Formats are keyed by id and owned by the plugin load that declared them; two with the same id are refused, naming both. The element is `HandoffFormatter(id, token, format)`.

**Manifest.** No capability is needed; a formatter has no network, forge or account access through this contract.

## The request: `proofread.handoff-request/1`

`format` is called with `(request, contract, document)`: the generation (echo it), the contract version **1**, and one JSON text:

```text
{ "schema": "proofread.handoff-request/1", "request": <generation>,
  "repository": { "kind": "pull-request", "forge": "GitHub", "repository": "owner/repo", "number": 12 | null,
                  "title": "...", "url": "..." | null }
              | { "kind": "local", "name": "...", "remotes": [ { "name": "origin", "url": "..." } ] },
  "revisions": { "comparison": "merge-base-to-head" | "tip-to-tip",
                 "base": { "name": "...", "id": "<full id>" }, "head": { "name": "...", "id": "<full id>" },
                 "merge_base": "<full id>" | null, "since": "<full id>" | null },
  "outcome": "what the reviewer asked for; empty when nothing was asked",
  "findings": [ { "text": "exactly as written", "scope": "comparison" | "file" | "line",
                  "path": "...", "old_path": "..." | null, "side": "original" | "modified", "line": 42,
                  "snippet": { "first_line": 40, "focus": 2, "lines": [ "...", "...", "..." ] },
                  "standing": "as-written" | "moved" | "unmatched", "moved_from": 40, "reason": "...",
                  "written_against": { "base": "<id>", "head": "<id>" } } ] }
```

`path`, `old_path`, `side`, `line` and `snippet` are present for the scopes that have them; `written_against` only when the finding was written against other revisions than `revisions`. `revisions.since` is the full id of the head the reviewer last read when the review was narrowed to what is new since; otherwise `null`. `base`, `head` and `merge_base` stay the review's own. When the review is of files that were not committed, `head.name` is `uncommitted changes`, or `uncommitted changes in <worktree>` (no reference has a space in its name), and `head.id` names a copy only Proofread has: do not offer it as a commit to look up. The request carries only the findings the reviewer selected for the handoff: never an unselected finding, the forge selection or summary, coverage, publication history, a token or a local path.

## The answer: `proofread.handoff-document/1`

`{ schema, request, media_type, file_name, text }`, and only those fields. Return `null` while not ready.

| Field | Rule |
| --- | --- |
| `schema` | `proofread.handoff-document/1` |
| `request` | the generation you were given |
| `media_type` | exactly the media type the format declared |
| `file_name` | the suggested name: non-empty, at most 100 characters, no path separator or any of `: * ? " < > |`, no control character, no leading `.`, no leading or trailing space or dot, not a reserved device name |
| `text` | non-empty, at most 512 KiB of UTF-8, no control character other than newline and tab |

## What the host refuses, and what the reviewer sees

An answer that breaks the contract is refused, and the panel shows why instead of a document: nothing is previewed, copied or saved. An answer for an older request is dropped. The host previews, copies and saves **exactly** the text it accepted, so the preview is what leaves. If no formatter is loaded (the plugin was disabled or failed to load) the panel says "No handoff format is available: the plugin that provides one is turned off or failed to load. Your draft and selection are untouched."

## What the host owns

Which findings are selected, the requested outcome, the preview, Copy and Save (UTF-8, to a temporary file renamed over the destination, asking before it replaces one), and the draft. Nothing starts an agent, opens a terminal or contacts a service; no publication record is made and no finding is marked sent. Unloading a plugin removes its formats and leaves the draft and the selection as they were.

## Example

`plugins/markdown-handoff`, the bundled formatter: its header explains how it quotes the reviewer's words and other people's.
