# Background analyzers

**Purpose.** An analyzer reads **one comparison** and answers with findings and coverage marks, in the background, so useful local work (a lint, a rule, a checklist) does not need every item accepted by hand. Only the reviewer starts a run (**Run <title>** in the Plugin runs view of the list column, which the palette's Run an analyzer… opens); the reviewer keeps working meanwhile. Everything an analyzer adds is private, attributed to the plugin and the run, in the selection like any finding of the reviewer (who can leave it out of a destination), and can be inspected and **undone as one run**.

**Registration and element.**

```js
import { AnalyzerRunner } from "proofread-native";
import { register_analyzer } from "proofread";

this.token = register_analyzer("example-analyzer", "Example analyzer");
// in render():
new AnalyzerRunner("example-analyzer", this.token, this.analyze);
```

`register_analyzer(id, title)` returns the load token. `id` and `title` are at most 64 characters. Two analyzers with the same id are refused, naming both. The element is `AnalyzerRunner(id, token, analyze)`.

**Manifest.** No capability is needed. This is a trusted contract, not a sandbox: an analyzer runs with the plugin's other access.

## What an analyzer can and cannot do

It can read one comparison and answer with **findings**, **withdrawals** of findings it contributed earlier, and **coverage marks**. It has no operation to select a finding for a destination (GitHub or a handoff), choose a verdict, submit, reply or export, or touch a finding or mark that is not its own. Its marks go through the same rule as every mark: a mark by the reviewer or by automatic coverage is never replaced, and with coverage Off nothing is recorded. A background run never silently chooses a verdict or publishes.

## The request: `proofread.analyzer-request/1`

`analyze` is called with `(request, contract, document)`: the generation (echo it), the contract version **1**, and one JSON text:

```text
{ "schema": "proofread.analyzer-request/1", "request": <generation>, "run": 3,
  "analyzer": "<your id>",
  "review": { "source": "...", "id": "..." },
  "repository": { ... as in proofread.handoff-request/1 ... },
  "revisions": { ... as in proofread.handoff-request/1 ... },
  "comparison": { "id": "...", "original": { "id": "...", "label": "main" },
                  "modified": { "id": "...", "label": "topic" } },
  "limits": { "files": 500, "side_bytes": 262144, "request_bytes": 4194304, "findings": 100,
              "withdrawals": 100, "revisions": 25, "marks": 1000, "finding_chars": 8000, "key_chars": 128 },
  "files_total": 7, "files_omitted": 0,
  "files": [ { "file": "<file id>", "path": "src/a.rs", "old_path": null | "src/old.rs",
               "status": "added" | "deleted" | "modified" | "renamed" | "mode-changed",
               "original": <side> | null, "modified": <side> | null } ] }

<side> = { "path", "content": "text", "text", "lines" }
       | { "path", "content": "binary", "media_type", "bytes" }
       | { "path", "content": "not-loaded", "media_type", "size": n | null }
       | { "path", "content": "omitted", "reason", "bytes" }
```

A side is `null` when the file does not exist there. `text` is the content the workspace has loaded, exactly. A `not-loaded` side carries no text; do not guess at it. A side over `side_bytes` or past the `request_bytes` budget is `omitted`, and a comparison of more than 500 files lists the first 500 and says how many it left out. There is no token, account, local path, other review, finding, selection or coverage in the request.

## The answer: `proofread.analyzer-result/1`

Return `null` while not ready (call `cx.notify()` when you are), or one object with only these fields:

```text
{ "schema": "proofread.analyzer-result/1", "request": <generation>,
  "findings": [ { "key", "text", "scope": "comparison" | "file" | "line",
                  "file": "<file id>", "side": "original" | "modified", "line": 42 } ],
  "withdraw": [ "<key you no longer stand by>" ],
  "coverage": [ { "file": "<file id>" } ] }
```

`findings`, `withdraw` and `coverage` may each be absent. `key` (at most 128 characters, no control characters, no leading or trailing space) is yours and must be stable: it names one observation across runs. `text` is at most 8000 characters. `file` is required for the file and line scopes, `side` and `line` (one-based, a real line of that side) for the line scope. At most 100 findings, 100 withdrawals and 1000 coverage entries per result, and at most 25 findings updated or withdrawn by one run.

- **Update.** Offer a key you contributed before with other words or place, and the host replaces that finding **only if the reviewer has not touched it** (edited, removed, or sent it; including it in or leaving it out of a selection does not count). A touched finding stays as the reviewer has it, and the run's record says you now say something else.
- **Withdraw.** List the keys you no longer stand by. Absence never withdraws: a partial result, a failed run or a run that found nothing deletes nothing. A key you cannot withdraw is refused as an item, with the reason that is true: the key was never contributed by this plugin, it was contributed and has since been withdrawn, it was contributed by a run that was undone, or it was contributed by another plugin. A key the reviewer removed changes nothing. A withdrawn key may be contributed again by a later run, and an update that names one adds it again.
- A key the reviewer removed is not brought back by a rerun.

## What the host refuses, and what the reviewer sees

The **whole** result is refused, writing nothing, when it is not an object, has an unknown or missing top-level field or another schema or request, a non-array list, or more entries than the bounds above. Otherwise each item stands alone: one that breaks the contract is refused **item by item**, counted, and its position and reason shown for the first 5 of them per run (the status line and the run's Inspect view say "7 refused; the first 5 are listed" when there are more), while the rest are applied. A run whose analyzer throws says so with the error's message (its first line, at most 600 characters); the stack and the plugin's local path are never shown. A run that does not answer within the host's timeout is ended and says so. The application writes an accepted answer only while the review is still at the comparison the run started on; otherwise it discards the answer and says so.

## Generation and staleness

A run belongs to the analyzer and the load that started it. Unloading or disabling the plugin drops its pending runs. Undo run reverses only what is still attributable to the run and never retracts a published comment.

## What the host owns

Starting a run, the draft, selection, coverage rules and attribution, Inspect and Undo run, the verdict and everything that is sent.

## Example

`fixtures/analyzer-plugin` turns every added or changed `TODO` line into a line finding, a file saying `FIXME` into a file finding and the run's totals into a comparison finding, and marks the files with neither marker covered. Its `MODE` constant demonstrates failure, a wrong schema, item-by-item refusals, and update and withdraw across runs.
