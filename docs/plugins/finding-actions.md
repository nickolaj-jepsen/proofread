# Finding actions

**Purpose.** A finding action is a named command on **one private finding**: "Mark as nit", "Copy as TODO". It appears in the menu of the finding's card, labelled with the action's name and the plugin's, and in a chooser (the palette's "Run a plugin's action on a finding…") that lists every action on every finding. The plugin answers with **one effect from a closed set**, and the host applies it.

**Registration and element.**

```js
import { FindingActionHandler } from "proofread-native";
import { register_finding_action } from "proofread";

this.token = register_finding_action("mark-as-nit", "Mark as nit");
// in render():
new FindingActionHandler("mark-as-nit", this.token, this.act);
```

`register_finding_action(id, title)` returns the load token. `id` is at most 64 lowercase letters, digits, `.`, `-` or `_`, starting with a letter or digit; `title` is at most 40 characters. An action is keyed by plugin and id. The element is `FindingActionHandler(id, token, act)`.

**Manifest.** No capability is needed.

## The request: `proofread.finding-action-request/1`

`act` is called with `(request, contract, document)`: the generation (echo it), the contract version **1**, and one JSON text:

```text
{ "schema": "proofread.finding-action-request/1", "request": <generation>,
  "action": { "id": "mark-as-nit", "title": "Mark as nit" },
  "review": { "repository": { ... as in proofread.handoff-request/1 ... },
              "revisions":  { ... as in proofread.handoff-request/1 ... } },
  "finding": { "text": "exactly as written", "scope": "comparison" | "file" | "line",
               "path": "...", "old_path": "..." | null, "side": "original" | "modified", "line": 42,
               "snippet": { "first_line": 40, "focus": 2, "lines": [ ... ] },
               "standing": "as-written" | "moved" | "unmatched",
               "moved_from": 40, "reason": "...",
               "written_against": { "base": "<id>", "head": "<id>" },
               "origin": { "plugin": "<title>", "run": 3 } | null,
               "edited_by_reviewer": false } }
```

`path`, `old_path`, `side`, `line` and `snippet` are present for the scopes that have them; `origin` is present when a background run wrote the finding. The request carries that one finding and the review's identity and revisions and nothing else of the draft: no other finding, selection, summary, coverage, publication history, account or local path.

## The answer: `proofread.finding-action-result/1`

`{ schema, request, effect, text }`: the generation echoed, one `effect`, and its `text`. Return `null` while not ready.

| `effect` | What the host does | Bound on `text` |
| --- | --- | --- |
| `suggest-text` | Opens the finding's own editor with `text`, saying "Suggested by <action> (plugin <name>)". Nothing changes until the reviewer saves; Cancel keeps the finding | at most 8000 characters |
| `copy-text` | Puts `text` on the clipboard and says which action and plugin did | at most 16 KiB |

`text` must be non-empty printable text (newline and tab are the only control characters). The set is **closed**: there is no effect that selects or deselects a finding for a destination, chooses a verdict, submits, replies, exports, saves a file, changes coverage, dismisses or triggers an update, or removes or creates a finding. Saving a suggestion is an ordinary reviewer edit of the reviewer's finding; a published copy is never changed.

## What the host refuses, and what the reviewer sees

A non-object answer, an unknown or missing field, another schema, an effect outside the set (the notice names the closed set), empty, oversized or unprintable text is refused, and a notice says why; nothing changes. An answer for an older request is dropped. The application also drops an answer whose finding changed or was removed, whose review is no longer on screen, or whose plugin was disabled before it answered, and says so.

## What the host owns

The finding, the editor, the clipboard, selection for any destination, the verdict, submission, export, coverage and the revision notice.

## Example

`fixtures/review-tools-plugin` provides **Mark as nit** (`suggest-text`) and **Copy as TODO** (`copy-text`); its `ACTION_MODE` constant makes it fail or answer badly.
