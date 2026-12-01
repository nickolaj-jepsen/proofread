# Comparison tools (viewers)

**Purpose.** A comparison tool is another way to show **one file's two sides**: a parsed record, a structured diff, a statistics view. The reviewer chooses it explicitly (**Show as**, beside the built-in **Text**, in the diff bar, which draws the chooser only where a plugin offers a tool; the palette lists the same choices as **Show as: …**); Proofread then asks the tool about the file on show and draws the tool's validated answer in a host-owned region with the tool's title and the plugin's name. The built-in text comparison remains available with or without a plugin and is what the reviewer returns to.

**Registration and element.**

```js
import { ComparisonSurface } from "proofread-native";
import { register_comparison_tool } from "proofread";

this.token = register_comparison_tool("line-stats", "Line statistics", "text/plain");
// optionally: register_comparison_tool(id, title, mediaType, ["application/octet-stream"])
// in render():
new ComparisonSurface("line-stats", this.token, this.compute);
```

`register_comparison_tool(id, title, mediaType, sourceMediaTypes?)` returns the load token. `id` is at most 64 lowercase letters, digits, `.`, `-` or `_`, starting with a letter or digit; `title` is at most 64 characters; `mediaType` (at most 128 characters) is the artifact media type the tool compares; `sourceMediaTypes` (at most four) are additional media types it accepts from sources that do not know its format (for example the generic `application/octet-stream` a local repository gives small binary files, which the tool validates for itself). A plugin may declare at most four tools; an id already declared by the plugin is refused. The element is `ComparisonSurface(id, token, compute)`.

**Manifest.** No capability is needed. `fixtures/viewer-plugin` asks for `storage` only.

## The request

`compute` is called with positional arguments, because the callback boundary carries scalars, not records:

| # | Argument | Meaning |
| --- | --- | --- |
| 1 | `generation` (number) | The comparison generation; echo it as `request` |
| 2 | `contract` (number) | The contract version, **2**. Refuse another |
| 3 | comparison id (string) | |
| 4, 5 | original and modified snapshot ids (strings) | |
| 6 | `path` (string) | The selected file's path |
| 7 to 10 | the original side: media type, schema, `encoding`, `bytes` | |
| 11 to 14 | the modified side: media type, schema, `encoding`, `bytes` | |

`encoding` is always `base64`; `bytes` is the canonical padded base64 of the side's content. Text sides arrive with media type and schema `text/plain` and are bytes like any other, so a tool declared for `text/plain` works on any text file of any review, whichever source supplied it (a local branch review, a pull request, a forge's review). The host carries the file the reviewer selected and never substitutes another.

## The answer: `proofread.comparison-result/1`

One object with exactly these fields; an unknown or missing field refuses the answer:

| Field | Type | Bound |
| --- | --- | --- |
| `schema` | string | `proofread.comparison-result/1` |
| `request` | whole number | the `generation` you were given |
| `summary` | string | at most 256 characters; shown as the result's headline |
| `original_digest`, `modified_digest` | string | 8 to 64 lowercase hex characters; your digest of each side, shown for the reviewer to compare |
| `rows` | array of `{text, changed}` | at most 128 rows, each `text` at most 256 characters, `changed` a boolean |

## What the host refuses, and what the reviewer sees

| Refused | Shown |
| --- | --- |
| The tool selected on a file whose side has another media type than the tool declared (or accepted as a source media type) | The region names the selected file and the media type; the host does not guess or substitute |
| A file with no original or no modified side (an added or deleted file) | "this comparison has no original side, so there is nothing to compare" (or modified) |
| A side the source did not load, or over 64 KiB | The file, the side and the size, and why; the tool is never called |
| A thrown error | "The comparison tool failed: ..." in the region |
| An answer that breaks the schema, or another generation | "The comparison result was refused: ..." in the region |

In every case the built-in text comparison, the draft, selections and coverage are untouched, and **Text** is one press away.

## Generation and staleness

A request carries the comparison generation and the plugin's load session. A result is accepted only if it echoes the current generation; choosing another file or comparison, unloading the plugin or loading a new copy of it discards the request and the result. A result for a review that is no longer on screen is never shown.

## What the host owns

Choosing the tool, choosing the file, the bytes (the tool parses its own format; the host never interprets them), drawing the result (a tool cannot style, replace or reach the region), and everything about the review. A comparison tool changes no coverage: looking at a file through a tool marks nothing reviewed.

## Composition

**One plugin may provide comparison tools** (up to four). A second plugin that declares one fails its own load naming both; the first keeps working. Two viewers for different media types in separate packages are not supported in v1: the host holds one owning plugin, one load session and one request and result for the family, and selects a tool by id alone. See [README.md](README.md#composition).

## Examples

- `fixtures/text-viewer-plugin`: a `text/plain` tool that counts lines gained and lost. Works on every text file of every review.
- `fixtures/viewer-plugin`: a tool for a structured record media type, reporting each side's size.
- `fixtures/comparison-plugin` (a combined test fixture): a tool that parses a binary record format and declares a `sourceMediaTypes` entry.
