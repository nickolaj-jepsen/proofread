# Proofread plugin contracts

Proofread's workspace (the file list, the diff, private findings, coverage, the draft, submission and the handoff) belongs to Proofread. A plugin adds named **contributions** to it through small, versioned contracts. It never replaces the workspace, and it never sends, selects, confirms, changes coverage or sees an account token.

A plugin is a directory with a `gpui-shell.json` manifest and a JavaScript entry module, run by the embedded GPUI Shell runtime. This index lists what a plugin can contribute in v1, how to run an example, what composes with what, and what every plugin can never do. Each contribution has a page of its own.

## Contribution kinds in v1

| Kind | What it adds | Host function | Host element | Page |
| --- | --- | --- | --- | --- |
| Forge provider | Opens reviews from a forge (and optionally lists them, reads threads, prepares replies, checks revisions, prepares a submission) | `register_forge_provider` | `ForgeReviews` | [forge-providers.md](forge-providers.md) |
| Comparison tool (viewer) | Another way to show one file's two sides | `register_comparison_tool` | `ComparisonSurface` | [comparison-tools.md](comparison-tools.md) |
| Review groups | Ordered groups for the outline of a sample or a forge's reviews | `register_grouping_provider` | `GroupingSurface` | [review-groups.md](review-groups.md) |
| File filter | Narrows the changed-file list of a branch review | `register_file_filter` | `FileFilter` | [file-filters.md](file-filters.md) |
| Finding action | A named action on one private finding, with one inert effect | `register_finding_action` | `FindingActionHandler` | [finding-actions.md](finding-actions.md) |
| Background analyzer | Findings and coverage marks the reviewer starts a run for | `register_analyzer` | `AnalyzerRunner` | [analyzers.md](analyzers.md) |
| Handoff format | The document an agent handoff is exported as | `register_handoff_format` | `HandoffFormatter` | [handoff-formats.md](handoff-formats.md) |

A plugin may also call `declare_headless()`. It has an effect only for a **bundled** plugin: such a plugin that draws nothing keeps no band in the plugin region. A manually installed plugin always shows its name and **Unload**.

The plugin views share one region below the comparison, side by side, each in its own column that scrolls. The region takes at most a fifth of the window (and at most 18 rems), however many views are loaded, and the comparison keeps at least half of the detail pane's body; in a pane too short for both, the region shrinks first, down to its heading.

The host module is `proofread`; the native elements come from `proofread-native`. The complete list of host functions is `HOST_MODULE_DECLARATIONS` in `crates/proofread-extensions/src/host.rs`, which is also the module's TypeScript declaration.

**Not in v1: a review-level command family.** The product specification lists "review commands" among the kinds of contribution; v1 does not have a family that lets a plugin add a command, a menu item or a key to the workspace. The nearest things are a finding action (a command on one finding, with a closed set of effects) and an analyzer (a run the reviewer starts). Core labels and commands are never added, renamed or hidden by a plugin.

## Contract versions

See [versioning.md](versioning.md): every request and answer names a versioned schema (`proofread.<name>/<n>`), what a version means, how a plugin states the version it was written for, and what happens on a mismatch.

## Examples

Every family has a runnable example package in this repository. The first column is the path from the repository root; the last column is what the package registers, as `kind:id`. A test loads each of these through the production loader and checks that exactly these contributions are registered, and that each package's header comment points at its contract page.

| Package | Contract page | Registers |
| --- | --- | --- |
| `fixtures/forge-example-plugin` | forge-providers.md | `forge-provider:example-forge` |
| `plugins/github` | forge-providers.md | `forge-provider:github` |
| `fixtures/text-viewer-plugin` | comparison-tools.md | `comparison-tool:line-stats` |
| `fixtures/viewer-plugin` | comparison-tools.md | `comparison-tool:size-view` |
| `fixtures/grouping-plugin` | review-groups.md | `grouping-provider:review-groups` |
| `fixtures/review-tools-plugin` | file-filters.md, finding-actions.md | `file-filter:tests-only`, `file-filter:docs-only`, `finding-action:mark-as-nit`, `finding-action:copy-as-todo` |
| `fixtures/analyzer-plugin` | analyzers.md | `analyzer:example-analyzer` |
| `plugins/markdown-handoff` | handoff-formats.md | `handoff-format:markdown` |

`plugins/github` and `plugins/markdown-handoff` are the bundled integrations. They use only what these pages describe, and the same loader as any other package: the only difference between a bundled and a manually installed plugin is that a bundled one loads at startup without an approval prompt and may hide its own band (see "Bundled and manual" below). A test runs the whole review journey with both installed manually.

`fixtures/comparison-plugin` is a test fixture that plays three roles in one package (a forge provider, a comparison tool for a binary format and review groups); it shows how a tool declares `sourceMediaTypes`, and is not a model for how to split a package. `fixtures/forge-spy-plugin` is an adversarial probe of the account-token boundary, and the remaining fixtures (`broken-plugin`, `incompatible-plugin`, `network-plugin`) exist to test failure and trust, not to be copied.

### Run an example

Plugins are found in two places:

- the plugin directory, `${XDG_DATA_HOME:-$HOME/.local/share}/proofread/plugins`: one directory per plugin, each with its own `gpui-shell.json`. Anything installed here is **manual**;
- the bundled directory, named by `PROOFREAD_BUNDLED_PLUGINS` (an installed application sets it; a development run has none unless you name it). Anything here is **bundled**.

To try a manual example without touching your own data, from the repository root, inside `nix develop`:

```sh
data="$(mktemp -d)"
mkdir -p "$data/proofread/plugins"
cp -r fixtures/text-viewer-plugin "$data/proofread/plugins/"
XDG_DATA_HOME="$data" PROOFREAD_BUNDLED_PLUGINS="$PWD/plugins" cargo run --locked -p proofread-app
```

Then press **Plugins…**, read the trust warning and the authority the plugin requests, and choose **Approve and load**. Nothing of a manually installed plugin runs before that. **Unload** (in the sheet, or on the plugin's band) removes its contributions and leaves the draft untouched; **Approve and load** again brings them back. The bundled plugins appear in the same sheet with a **Load** button.

Each example's header comment says what to do with it. For example, with the text viewer loaded, open a pull request or a branch review, choose **Line statistics** in **Show as**, and the viewer's result for the selected file is shown with the plugin's name. With `fixtures/forge-example-plugin` loaded, **Open pull request** accepts `https://forge.example.test/acme/widgets/pull/7`.

The manifest is the GPUI Shell manifest (`id`, `name`, `version`, `entry`, optional `shell-version`, `dependencies` and `capabilities`). `capabilities` is permission: it is shown to the reviewer before anything runs, and the runtime grants exactly what it names, starting from nothing. None of the contributions here needs any capability; the examples request none (or only `storage`).

## Composition

Any number of plugins may be loaded together; each load has its own session token, and unloading one removes only what it owns.

| Contribution | How many plugins may provide it |
| --- | --- |
| Forge provider | Any number, keyed by provider id; a duplicate provider id is refused |
| Handoff format | Any number, keyed by format id; a duplicate id is refused naming both |
| File filter, finding action | Any number, keyed by plugin and id |
| Analyzer | Any number; a duplicate analyzer id is refused naming both |
| Comparison tool | **One plugin** (that plugin may declare up to four tools). A second plugin that declares one fails its own load with a message naming both; the first keeps working |
| Review groups | **One plugin** (one provider). Same rule |

The limit on comparison tools and groups is a v1 limit, not a design goal. The comparison bridge holds one owning plugin, one load session and one request and result at a time, and a tool is chosen by its id alone; allowing several owners means giving each tool its own owner and session and choosing by plugin and id. Review groups have one outline, so several providers would also need a rule for merging their groups. Neither is part of v1.

## What the host owns

Whatever plugins are loaded, these are Proofread's, and no contribution has an operation for them: choosing and selecting (files, findings, a verdict, a format), confirming and sending (a reply, a submission, a copy or a save), coverage (marks, mode and counters), the draft and its durability, the revision notice and **Update review**, the account connection and the account token, the network, and the labels, keys and layout of the workspace. A plugin is handed plain data, answers plain data, and the host validates the answer before it is used.

This is the cooperating-plugin rule of a trusted release. Installing a plugin trusts its code with the review data it is given; the contracts keep a cooperating plugin inside a small vocabulary and keep a failing one from costing the reviewer's work. They are not a sandbox against hostile code.

## Failure and disablement

A plugin that throws, answers with something the contract refuses, or answers late fails only its own contribution: the workspace says so in words, the built-in alternative remains, and the draft, selections, coverage and publication history are untouched. Disabling a plugin removes its contributions and leaves the same files byte for byte. If the plugin that supplied the review on screen is disabled, the workspace says that plugin is no longer loaded and shows no review; the draft stays on disk, and loading the plugin and opening the same review again brings it back.
