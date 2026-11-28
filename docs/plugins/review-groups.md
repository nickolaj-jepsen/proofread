# Review groups

**Purpose.** A grouping provider organizes the **outline** of a review that has several comparisons: the built-in sample, or a forge's reviews. It derives ordered, named groups (for example "Review notes", "Source modules") from a description of the review, and Proofread's own outline presents and navigates them. Groups organize; they never change what a comparison shows.

**Registration and element.**

```js
import { GroupingSurface } from "proofread-native";
import { register_grouping_provider } from "proofread";

this.token = register_grouping_provider("review-groups", "Fixture review groups");
// in render():
new GroupingSurface("review-groups", this.token, this.groups);
```

`register_grouping_provider(id, title)` returns the load token; `id` at most 64 characters, `title` at most 64. One provider per plugin; **one plugin** may own the family. The element is `GroupingSurface(id, token, groups)`.

**Manifest.** No capability is needed.

## The request

`groups` is called with `(generation, contract, source, comparisons)`:

| Argument | Meaning |
| --- | --- |
| `generation` | the review generation; echo it as `request` |
| `contract` | the contract version, **1**; refuse another |
| `source` | the review source's identity (string) |
| `comparisons` | an array, at most 256, of `[id, original, modified, files]`: the comparison id, the original and modified snapshot ids, and `files`, an array of `[fileId, path, status]` (at most 512 files in all) |

## The answer: `proofread.review-groups/1`

`{ schema, request, groups }`, nothing else. `groups` has at most 8 entries, in the order the outline should show them (the host never sorts or renumbers):

```text
group     = { id, title, explanation, references: [ reference ] }     // id <= 64, title <= 80, explanation <= 400 characters
reference = { comparison, original, modified, files: [ <file id> ] }  // at most 8 references per group, 16 files each
```

A reference names a comparison, the snapshot pair and the files **by identity**, exactly as the request gave them; the host never resolves a destination by list position.

## What the host refuses, and what the reviewer sees

A result for another generation, an unknown or missing field, a duplicate group id, an unknown comparison, a snapshot pair that does not match, an unknown file, or a value over its bound is refused with the offending group named; the outline says the groups were refused and why, and the built-in outline order is used. A source with no review to describe (the local Git source) leaves the provider suspended, and the outline says it has nothing to organize.

## Generation and staleness

Only a result that echoes the current generation, from the load that owns the provider, is stored. Unloading the plugin removes the groups; the outline returns to its own order and nothing else changes.

## What the host owns

The outline, selecting a group, navigating to a file, and the review itself.

## Composition

One plugin may own review groups. A second that declares a grouping provider fails its load naming both. Several providers would need a rule for merging their groups into one outline, which v1 does not define. See [README.md](README.md#composition). For the changed-file list of a branch review, use [file filters](file-filters.md), which any number of plugins may provide.

## Example

`fixtures/grouping-plugin` derives its groups ("Application composition", "Workspace layout", "Sample documentation", "Review record") from the review context it is given, and a topic with no matching file contributes no group.
