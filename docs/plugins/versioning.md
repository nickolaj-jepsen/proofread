# Versioning

Contracts are versioned by the **schema name** they travel under, and a plugin states the version it was written for by the schema names it emits and by the contract number it checks. There is no field in the manifest for a Proofread contract version.

## What a version means

Every request the host builds and every answer it accepts is a JSON-like object that names a schema, `proofread.<name>/<n>`:

| Schema | Direction | Page |
| --- | --- | --- |
| `proofread.forge-reviews/2` | answer to `list` and `open` | [forge-providers.md](forge-providers.md) |
| `proofread.forge-fetch/1` | answer asking the host to read | [forge-providers.md](forge-providers.md) |
| `proofread.forge-failure/1` | answer saying why not | [forge-providers.md](forge-providers.md) |
| `proofread.forge-threads/1` | answer to `threads` | [forge-providers.md](forge-providers.md) |
| `proofread.forge-write/1` | answer to `reply` and `submit` | [forge-providers.md](forge-providers.md) |
| `proofread.forge-comment/1` | answer after a confirmed reply | [forge-providers.md](forge-providers.md) |
| `proofread.forge-revisions/1` | answer to `revisions` | [forge-providers.md](forge-providers.md) |
| `proofread.forge-submitted/1` | answer after a confirmed submission | [forge-providers.md](forge-providers.md) |
| `proofread.comparison-result/1` | answer of a comparison tool | [comparison-tools.md](comparison-tools.md) |
| `proofread.review-groups/1` | answer of a grouping provider | [review-groups.md](review-groups.md) |
| `proofread.file-filter-request/1`, `proofread.file-filter-result/1` | request and answer of a filter | [file-filters.md](file-filters.md) |
| `proofread.finding-action-request/1`, `proofread.finding-action-result/1` | request and answer of an action | [finding-actions.md](finding-actions.md) |
| `proofread.analyzer-request/1`, `proofread.analyzer-result/1` | request and answer of an analyzer | [analyzers.md](analyzers.md) |
| `proofread.handoff-request/1`, `proofread.handoff-document/1` | request and answer of a formatter | [handoff-formats.md](handoff-formats.md) |

The number after the slash is the version of that one shape. Within a version, the host never changes the meaning of a field or removes one; it may add an **optional** field to something it sends, and it may start accepting an **optional** field in an answer, so a plugin must ignore request fields it does not know, and an answer written before the optional field existed stays valid. (The analyzer answer's `withdraw` is an example: it was added to version 1 as optional.) A change that is not that compatible is a new version under a new name: the old version is then refused with a message that names the version the host expects (for example, a forge provider that answers with the retired first version of the review set is told the schema is not `proofread.forge-reviews/2`), and a plugin that wants the new shape is rewritten for it. Versions are per shape, not per family: the forge family carries several schemas, and only the review set is at version 2.

## How a plugin states the version it was written for

1. **By the schema it emits.** An answer must carry the exact schema string. This is the plugin's declaration.
2. **By the contract number it checks.** Where the host calls a plugin function with a leading `contract` argument, that number is the version of the whole call: the order and meaning of its other arguments. A plugin written for one number should refuse another (`throw new Error(...)`) rather than guess. The numbers in v1:

   | Call | Contract number |
   | --- | --- |
   | comparison tool computation | 2 (`ARTIFACT_CONTRACT_VERSION`) |
   | review groups computation | 1 (`REVIEW_GROUP_CONTRACT_VERSION`) |
   | handoff formatter | 1 (`HANDOFF_CONTRACT_VERSION`) |
   | analyzer | 1 (`ANALYZER_CONTRACT_VERSION`) |
   | file filter | 1 (`FILTER_CONTRACT_VERSION`) |
   | finding action | 1 (`ACTION_CONTRACT_VERSION`) |

   A forge provider's function has no contract number; its operations carry the schema names above.
3. **The manifest does not say.** `gpui-shell.json` has an optional `shell-version`: the oldest GPUI Shell **runtime** release the plugin runs on. Proofread embeds one runtime, and a plugin that names a newer one than it embeds is rejected before any of its code runs; the plugin sheet lists it as a problem (for example "requires gpui-shell 99.0.0") and every other plugin loads normally. That is a runtime check, not a Proofread contract check. The `fixtures/incompatible-plugin` package demonstrates it.

## What happens on a mismatch

| Situation | What happens |
| --- | --- |
| The manifest asks for a newer `shell-version` than the embedded runtime | The plugin is not loaded and is listed as a problem; nothing of it runs |
| An answer carries a schema the host does not accept for that call | The host refuses the answer and says which schema it expected; the contribution shows that message, the built-in alternative remains, the draft is untouched |
| An answer breaks the schema (unknown or missing field, wrong type, out of bound) | The same: refused whole, or, for an analyzer's findings, refused item by item with the reason shown |
| The plugin receives a contract number it was not written for and throws | The call fails; the failing contribution says so and nothing else changes |
| The answer is for an older request | Dropped as stale, without a message |

A failure never leaves a half-applied result: an answer is validated as a whole before the host uses any of it.

## Stability of the numbers in this release

Every number in the table above is the first public version of its shape except `proofread.forge-reviews/2`, which replaced a form that carried file bytes as arrays of numbers with canonical base64 text, and the comparison call's contract number 2 (file sides as base64 text with an explicit encoding). Both are described on their pages. The host does not accept the earlier forms.
