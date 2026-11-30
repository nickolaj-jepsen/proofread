# File filters

**Purpose.** A file filter narrows the **changed-file list of a branch review** (a local branch comparison or a pull request): "Tests only", "Docs only", "Files touching the parser". The workspace draws the list, the **Show** control at the head of the Files tab (and the palette's "Filter the changed files…") and what a filter hides; the plugin only answers which files it keeps. Grouping organizes the outline of a sample or a forge's several reviews and allows one owning plugin; filters are keyed by plugin and id, so any number of plugins may each provide some.

**Registration and element.**

```js
import { FileFilter } from "proofread-native";
import { register_file_filter } from "proofread";

this.token = register_file_filter("tests-only", "Tests only");
// in render():
new FileFilter("tests-only", this.token, this.filter);
```

`register_file_filter(id, title)` returns the load token. `id` is at most 64 lowercase letters, digits, `.`, `-` or `_`, starting with a letter or digit; `title` is at most 40 characters and is what the reviewer reads, always together with the name of the plugin. A filter is keyed by plugin and id; the same plugin declaring one id twice is refused. The element is `FileFilter(id, token, filter)`.

**Manifest.** No capability is needed.

## The request: `proofread.file-filter-request/1`

`filter` is called with `(request, contract, document)`: the generation (echo it), the contract version **1**, and one JSON text:

```text
{ "schema": "proofread.file-filter-request/1", "request": <generation>,
  "filter": { "id": "tests-only", "title": "Tests only" },
  "comparison": "<comparison id>",
  "files": [ { "file": "<file id>", "path": "src/lib.rs", "old_path": "src/old.rs" | null,
               "status": "added" | "deleted" | "modified" | "renamed" | "mode-changed" } ] }
```

It carries the changed files of the one comparison on screen, in the list's order, and nothing else: no file content, finding, coverage, selection, publication history or account. At most 1000 files, each id and path at most 1024 characters; a larger review is not offered to filters, and the workspace says so.

## The answer: `proofread.file-filter-result/1`

`{ schema, request, keep }`: the generation echoed, and `keep`, an array of the file ids the filter keeps (each once, each one the request carried). Return `null` while not ready; the host asks again when the plugin's view renders.

## What the host refuses, and what the reviewer sees

An answer that is not an object, has an unknown or missing field, has another schema, whose `keep` is not an array of strings, names a file the request did not carry or names one twice is refused. The list returns at once to every file, with the same file selected, and says why ("The filter Tests only (plugin Example review tools) did not work: ..."). If the plugin is disabled or unloaded, the list says the filter went away with its plugin. An answer for an older request is dropped.

## Generation, staleness and the reviewer's state

A filter is a reading aid of the window it was chosen in; it is not saved, so a restart lists every file. After **Update review** the filter is asked again about the new comparison and an answer for the earlier one is dropped. While a filter is on, the list says in words how many files it shows and what the hidden ones add up to; the coverage total still counts every file of the review.

## What the host owns

The list, the control, the selection of a file, coverage, findings and the draft. A filter cannot select, mark, send, hide from the review, rename or remove a control, or draw in the list. Disabling the plugin never hides a file.

## Example

`fixtures/review-tools-plugin` provides **Tests only** and **Docs only** (and the finding actions of [finding-actions.md](finding-actions.md)); its `FILTER_MODE` and `HOLD` constants make it fail, answer badly or answer late, which is how its tests exercise this contract.
