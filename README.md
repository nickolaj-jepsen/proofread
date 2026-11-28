# Proofread

Proofread is a native Linux desktop app for reviewing local Git changes. Its Rust workspace includes the GPUI interface, Git adapter, review model, diff tools, and extension host.

## Develop

On x86-64 or AArch64 Linux, install Nix with flakes and the `nix-command` feature enabled. From the checkout:

```sh
nix develop
cargo run --locked -p proofread-app
```

Launching the window needs a graphical session. The development shell supplies Rust, just, and the native build and runtime libraries.

First-party plugins live under `plugins/` and are bundled with the installed app. A development run has no bundled directory unless you name it, so to try **Open pull request** (Ctrl-Shift-P) point the app at the checkout's plugins:

```sh
PROOFREAD_BUNDLED_PLUGINS="$PWD/plugins" cargo run --locked -p proofread-app
```

Proofread, not the GitHub plugin, keeps the access token you connect for a private pull request (a file under the app's data directory, protected as described under "Where your files are kept"), and sends it only to the GitHub API address. Set `PROOFREAD_GITHUB_API_URL` to use another endpoint, such as a GitHub Enterprise server or a local test server.

### Where your files are kept

Private work (drafts, coverage, replies, publication records, the workspace file) lives in the per-user **state** directory; the connected account and plugin storage live in the per-user **data** directory. One rule decides both, and it never falls back to a temporary or working directory.

| Platform | State directory | Data directory |
| --- | --- | --- |
| Linux and other Unix | `$XDG_STATE_HOME/proofread`, else `~/.local/state/proofread` | `$XDG_DATA_HOME/proofread`, else `~/.local/share/proofread` |
| macOS | `~/Library/Application Support/proofread/state` | `~/Library/Application Support/proofread/data` |
| Windows | `%LOCALAPPDATA%\proofread\state` (else `%APPDATA%`, else `%USERPROFILE%\AppData\Local`) | `...\proofread\data` |

An absolute `XDG_STATE_HOME` or `XDG_DATA_HOME` is honoured on every platform. Relative or empty values are ignored. If no directory can be determined, the title band says "Your drafts, coverage and account will not be kept", nothing is written, and connecting an account is refused with the reason.

The access token is one file per provider under `accounts/` in the data directory, written to a sibling file and renamed into place. On Linux, macOS and other Unix it is created with mode `0600` (owner only). On Windows there are no mode bits: the file relies on the default access list of the `%LOCALAPPDATA%` tree, which admits only you, the system and administrators. The Windows and macOS rules are table-tested on any host but have not been run on those systems.


## Write a plugin

[docs/plugins/](docs/plugins/README.md) is the contract reference for plugin authors: every contribution kind (forge provider, comparison tool, review groups, file filter, finding action, background analyzer, handoff format), its versioned request and answer schemas, what the host refuses and what the reviewer then sees, what a plugin can never do, how plugins compose, [how contracts are versioned](docs/plugins/versioning.md), and a runnable example package for each kind with the commands to run it. A test fails when a page and the host disagree.

## Read a branch review

**Compare…** (Ctrl-Shift-D) reviews a feature branch against a target without checking either out; **Open pull request** reads a GitHub pull request in the same reader. A pull request of up to 300 files opens from its link: GitHub's comparison lists its changed files on its first page, no more than 300, and says nothing when it cut the list, so Proofread checks the list against the pull request's own count. When the list is shorter than that count the review is refused as too large, naming both numbers; when exactly 300 files are listed for revisions the pull request no longer has, the review opens and says near the file list that it may be cut off at 300. A pull request of more than 40 files lists every file at once and reads a file's content when you open it (a file that cannot be read says why and stays listed); one over 300 files says in words that it cannot be opened in full, with the limit and its file count. The changed files are the navigator and the selected file's diff is the working view. In a window too narrow to keep the list beside a diff of useful width, the list gives up its column and the same files are one command away.

| Keys | Action |
| --- | --- |
| Up, Down, Home, End | Choose a file in the list; the diff follows |
| `[` `]` / `p` `n` | Previous or next file / change, from the list or the diff. A change is one run of added or removed lines; at a file's last (first) change, `n` (`p`) moves to the next (previous) file and says so |
| Enter / Esc | List to diff / diff back to the list (the file picker when the list has no column) |
| Up, Down, PgUp, PgDn, Home, End | Scroll the diff once Enter has handed it the keyboard; Shift-Up and Shift-Down select lines. Long lines wrap, so nothing is cut off sideways |
| `?` | Show or hide the keys on screen in a window too narrow to keep them there (they are always shown at laptop width) |
| Ctrl-G | Go to a changed file by name |
| Ctrl-Alt-J | Choose a plugin's file filter (see below), when a loaded plugin provides one |
| Ctrl-Alt-K | Choose a plugin's finding action and the finding to run it on (see below) |
| Ctrl-Shift-H | Show or hide the feature's commits, or the pull request's description |
| Ctrl-Shift-T | Switch between the merge base and tip to tip |

The title bar keeps every command reachable at every width. Below 60 rem (the 40 rem minimum window included) **Open pull request**, **Open sample review**, **Compare branches** and **Check out branch** share one **Commands…** button whose chooser names each by task and key; the breadcrumb (with **Inspect ref…** and **Stop**), the source choice and **Plugins…** stay on the bar, and nothing is clipped or drawn over another control.

### Narrow the file list with a plugin's filter

A loaded plugin may provide **file filters**. When one does, the head of the changed-file list has a **Filter: All files** button (Ctrl-Alt-J from anywhere; Tab reaches it and Enter presses it) that opens a chooser: **All files** is always first and always available, and every plugin filter is named with its provider, for example "Tests only · from Example review tools (plugin)". The same choices are the first rows of the **Go to file** picker (Ctrl-G), which is where the list lives in a narrow window.

While a filter is on, the list says so in words: "Showing 2 of 5 files · filter: Tests only (plugin Example review tools)" with a **Show all** button, and, in the same line, what the hidden files add up to: "Hidden: 3 not reviewed · 1 needs another look · 1 with findings · 1 changed in the update". The coverage total still counts every file of the review. `r` (mark reviewed and go to the next file) stays inside the listed files and says when not reviewed files are hidden ("No listed file follows that is not reviewed. 3 not reviewed files are hidden by the filter; choose Show all to reach them."); arrows, `[` `]` and `n` `p` move among the listed files only. If the file you were on is hidden when the filter is applied, the selection moves to the first listed file and the list says so; that move marks nothing reviewed beyond what the ordinary rule gives.

A filter is a reading aid of the window it was chosen in: it is not saved, so a restart lists every file. After **Update review** the filter is asked again about the new comparison, and an answer for the earlier one is dropped. If the plugin is disabled or unloaded, fails, or answers something the contract refuses, the list returns at once to every file with the same file selected and a note ("The filter Tests only went away with its plugin Example review tools; all files are listed again."); the draft, selections, coverage, reading position and anything open in an editor are untouched. Disabling the plugin never hides a file, and loading it again offers the filter again without choosing it for you. A plugin that is not approved offers nothing.

**What a filter cannot do.** It chooses which files are listed. It cannot select, mark, send or hide anything from the review, rename or remove a control, or draw in the list.

### Run a plugin's action on a finding

A loaded plugin may provide **finding actions**. Each is a button on the finding's card in the diff and on its row in the draft, labelled with the action's name ("Mark as nit", "Copy as TODO"); its tooltip and its accessible name add where it comes from ("Mark as nit · from Example review tools (plugin)"). Tab reaches the buttons and Enter presses one. **Ctrl-Alt-K** lists every action on every finding in one chooser, each row naming the action, its provider and the finding.

The plugin is told about that one finding (its words, place, snippet and attribution) and the review's identity and revisions; it is not told about the rest of the draft, your selections, coverage or what was sent. It answers with one effect from a closed set that Proofread applies itself:

- **Suggest text**: the finding's own editor opens with the suggested words and says "Suggested by <action> (plugin <name>). Nothing changes until you save (Ctrl+Enter); Cancel keeps the finding as it is." Saving is an ordinary edit of your finding: on a finding an analyzer wrote it becomes "Edited by you since …", and a published copy is never changed.
- **Copy text**: the text goes on the clipboard and a notice names the action and the plugin ("Copied the text from Copy as TODO (plugin Example review tools) to the clipboard. The finding was not changed.").

An action that fails, answers with anything else, or answers after the finding changed, was removed, the review moved on or its plugin was disabled changes nothing and the notice says why.

**What a plugin cannot do here, by design.** No effect selects or deselects a finding for GitHub or a handoff, chooses a verdict, submits, replies, exports, saves a file, marks coverage, dismisses or triggers an update, removes a finding or creates one (analyzers create findings). Privacy, selection, the revision notice and **Update review**, the submission's verdict, preview and confirmation, and the handoff's copy and save are Proofread's own, whatever plugins are loaded; core labels and commands are never renamed or hidden by a plugin. This is the cooperating-plugin rule of a trusted release, not a defence against hostile code.

**The contracts** are `register_file_filter(id, title)` with the native `FileFilter` element (request `proofread.file-filter-request/1`, answer `proofread.file-filter-result/1`: at most 1000 files in a request, each id and path at most 1024 characters; `keep` names only files the request carried, once each) and `register_finding_action(id, title)` with the native `FindingActionHandler` element (request `proofread.finding-action-request/1`, answer `proofread.finding-action-result/1`: effect `suggest-text` up to 8000 characters or `copy-text` up to 16 KiB, printable text). Both are versioned, keyed by plugin and id so any number of plugins may each provide some, answer by generation (a late answer for an older request is dropped), and are documented on `crates/proofread-extensions/src/filter.rs` and `action.rs`. The runnable example for both is `fixtures/review-tools-plugin` (read its header; its `FILTER_MODE`, `ACTION_MODE` and `HOLD` constants make it fail, answer badly or answer late, which is how its tests exercise the contracts). Grouping (`register_grouping_provider`) is a separate family for the review outline of a sample or a forge's several reviews, with one provider per plugin; filters are the family for a branch review's file list.

## Write private findings

In a branch review or a pull request you can write findings that stay on this device: about a line, a file (including a rename, a binary file or one too large to show), or the whole comparison. A finding may be a question, a note or a defect. Writing, editing or removing one sends nothing and marks nothing reviewed. The draft is saved as you work, one file per review, under `drafts/` beside the workspace state file (the state directory above), and an unreadable draft file is treated as an empty draft (an unreadable publication file is not: see "What was published"). The review you were reading comes back on the next start, at the same revisions, mode, file and change, even after a crash: its place is written to `workspace.json` as you read, and a branch or pull request that moved on while the application was closed is still read at the revisions you pinned. A review that cannot be reopened (the repository is gone, a revision was removed, the pull request cannot be fetched) is named with the reason and a retry, and its findings stay readable. Closing never asks you to publish or discard a draft; only a finding you are still typing, and have not saved, holds the close back. Ctrl-Q (Cmd-Q on macOS) quits the same way as closing the window, so that rule applies to it too.

| Keys | Action |
| --- | --- |
| Ctrl-Alt-L | Write on the selected line. With no line selected it selects the first line of the current change (`p` `n` choose the change); Shift-Up and Shift-Down move the selection, and a run of lines is written on its last line. Clicking a line number, or the diff's add control beside a line, chooses either side |
| Ctrl-Alt-F | Write on the file the diff shows |
| Ctrl-Alt-C | Write on the whole comparison |
| Ctrl-Alt-D | Show or hide the private draft, which lists every finding with the revisions and line text it was written against, and leads to each; Esc closes it |
| Ctrl-Enter / Esc | Save / cancel in the finding editor |
| Ctrl-Shift-U | Update the review to the newer revision that was announced (see below) |
| Ctrl-Alt-U | Check for a newer revision now |

### When the branch or pull request moves

A review is pinned to the revisions you opened it at, and stays there. Proofread looks at the branches of a local review every few seconds, when the window is activated and when you ask (Ctrl-Alt-U, or Check in the header); those are reference lookups and never touch the working tree, index or refs. A pull request is looked at when you ask, when it is resumed, when the window is activated and about once a minute while it is on screen, with one GET of the pull request itself through the host (no account is needed for a public one). A newer revision is announced in the review header (`The feature branch moved: abc1234 → def5678 (2 new commits)`, `…was rewritten…`, `GitHub has a newer head…`, or that a branch was deleted); nothing else on screen moves, no open editor is disturbed, and Not now puts the notice aside until the revision moves again. A check that could not be made says so in the header.

Update review (Ctrl-Shift-U, or the button) reads the newer revisions first and replaces the review in one step; if they cannot be read the review stays as it was, with a retry. It waits while a finding or reply editor is open, so no typed words are ever taken away. Every private finding is kept with what it was written on. A line finding is placed on its new line only when its text and its two lines of context are found at exactly one place in the same side of the same file (a file is followed through a rename only when the new comparison records it); otherwise it is marked unmatched, listed in the draft and at its file's header, and you keep it, place it on the line selected in the diff, or remove it. You stay on the same file, at the same change when that file's change is identical, otherwise at its top, with a note saying why; files whose change differs are marked "changed since your last read" until you clear the markers. The updated pins, findings and notes are what a restart reopens. Coverage across an update: a mark is carried only for a file whose change is identical (before and after paths, contents and modes), so a new commit id, a content-identical rebase or an unrelated push keeps it. A covered file whose change differs is not counted as reviewed: its row says "needs another look" with the reason (renamed or moved, final content changed, only the baseline changed while the final file is identical, or file mode changed), the coverage strip adds "N need another look" to the total, and the summary says "N files you had reviewed changed and need another look" and, for a covered file that left the review, "N files you had reviewed are no longer in the review". The earlier mark stays inspectable (who made it, and when), `r` stops at the file, marking it again replaces the earlier mark, `u` removes it, and if the change returns to what was marked the mark counts again. "Clear markers" clears only the changed-since-your-last-read markers, never this. With coverage Off none of it is shown or collected, and nothing is erased. In Automatic mode an update is not leaving a file: the end of a diff seen before an update never marks the changed file. A pull request file's identity is its path (and the path it was renamed from) with the content read at the merge base and at the head and its file mode on each side, which the GitHub provider reads from the Git trees of the merge base and the head (one read per directory a changed file lives in, or one recursive read per side for a pull request that touches more than 24 directories). A mode-only change is therefore named as in a local review ("Mode changed 100644 → 100755 (now executable), content unchanged"), and a mark does not carry across a mode change. When a tree cannot be read (it is truncated, too large, or GitHub refuses it) the review still opens, the header says "File modes are not known for this review, so a mode-only change cannot be identified", a file with no changed lines is captioned "No lines changed · file modes not known", and marks are carried on paths and contents only, which the update summary says. Marks of files that left the review are kept and counted in no total. A finding that was selected for the forge and whose line is no longer found is taken out of the selection (an unplaced line is never sent); the update summary and the submission dialog say which ones, in their own words, until you have seen the dialog or changed the selection.

## Submit a review to GitHub

On a pull request you can send selected findings, with a verdict, as one GitHub review. Nothing is sent until you have read a preview and confirmed it, and nothing outside what you selected is ever part of it.

1. **Select** the findings that go to GitHub. A new finding is not selected. In the draft (Ctrl-Alt-D) each finding says in words whether it is "Selected for GitHub" or not, and its Select button (Tab to it, then Enter or Space; or click) toggles it. Selection is saved with the draft, so it survives a restart, and it belongs to GitHub alone: a later destination, such as an agent handoff, keeps its own selection. A line finding whose line could not be found after a review update cannot be selected (the update also releases it if it was); place it on a line, keep it as it is, or remove it, as before.
2. **Submit review…** (Ctrl-Alt-S, or the button in the draft's heading) opens the dialog. Choose a **verdict**: Comment, Approve or Request changes. None is chosen for you, and the control that continues says why it is unavailable until one is. The verdict is your own decision: it is independent of coverage and of how many findings are selected, nothing about unreviewed files blocks it, and submitting marks no file reviewed. Approve needs no text at all; Comment and Request changes with no selected finding need a **summary**, and the dialog says so before anything is asked of GitHub. The summary is kept with the draft across closing the dialog and a restart. If a finding or a reply is still open in its editor, Proofread asks you to save or cancel it first; nothing is lost either way.
3. **Review submission…** (Ctrl-Enter in the summary) asks the provider to prepare the review. Before the preview is offered, and again when you confirm, Proofread reads where the pull request is now. If its head or base is not the one you are reading, the submission pauses: nothing is sent, the old and new ids are shown, and Update review (Ctrl-Shift-U) is the way on; your summary, verdict and selection are kept. A provider that cannot say where the pull request is now is not asked to submit at all.
4. The **preview** is drawn from the request that would be sent, so what you read is what is sent: the repository, pull request number and title, the account it is posted as, the full head commit the comments are attached to and the base, the verdict in words, the summary and general feedback exactly as sent, and each comment on a line with its file, side, line number and exact words. A finding that moved after an update is shown at its current line with "moved from line N". Ctrl-Shift-Enter (or **Submit** in the preview) sends it, once; Esc or **Back to editing** sends nothing.

How each kind of finding is sent, with no quiet conversion:

| Finding | Sent as |
| --- | --- |
| On a line | An inline comment at its current line, on the original (`LEFT`) or modified (`RIGHT`) side |
| On the whole comparison | General feedback in the review body, after the summary |
| On a file | GitHub reviews have no file-level comments, so it goes in the review body under the file's path, and the preview says so in words; deselect it to keep it out |

Before preparing, the GitHub provider reads GitHub's own diff of the pinned revisions and checks that every line comment is on a line the diff contains (GitHub refuses any other). A line outside it blocks the submission with a message naming the finding; it is never moved to another line, the file or the summary. For a file whose diff GitHub does not give (large and binary files come with no `patch`) there is nothing to check against, so the comment is sent as it is and GitHub's own answer is shown if it refuses it.

What came of it is said as it is, and none of it is ever shown as success when it was not:

- **Submitted**: the verdict, the commit and the review's link are shown, the findings that were sent are released from the selection so a second submission does not send them again by default, and the summary is cleared. The private originals stay in the draft, unchanged and editable. What was sent is recorded first (see below).
- **Not accepted** (GitHub answered with an error, such as 422 for approving your own pull request or a line outside the diff, or 401, 403 or 404): GitHub's message is shown, nothing was published, and the draft, summary, verdict and selection are kept. It is recorded as *not submitted*. Trying again is your choice; Proofread never retries.
- **No answer**: it is not known whether GitHub received the review, so nothing is reported as submitted, the pull request's address is shown to check, and nothing is sent again automatically. It is recorded as *not confirmed*.
- **No account connected**: a review is posted as your GitHub account; the dialog says so and offers the account dialog (Ctrl-Shift-P). Everything is kept.
- A local branch review has no forge to submit to and says so; a provider that does not declare the operation says it takes no reviews from Proofread.

Opening another review, or closing the dialog, drops a prepared review that was not confirmed.

| Keys | Action |
| --- | --- |
| Ctrl-Alt-S | Open the submission dialog |
| Ctrl-Alt-H | Open the publication history (also **History** in the draft's heading); Tab through it, Space presses a button, Esc closes |
| Tab, Enter or Space | Select a finding in the draft; in the preview, Back to editing or Submit |
| Ctrl-Alt-1 / 2 / 3 | Choose Comment / Approve / Request changes, from anywhere in the dialog (the summary field keeps Tab for itself); a verdict the provider does not declare is shown as not offered |
| Ctrl-Enter | In the summary: prepare the review and show the preview |
| Ctrl-Shift-Enter | In the preview: send the review, once |
| Esc | Close; nothing is sent and everything is kept |

## Hand findings to an agent

A **handoff** is a self-contained Markdown task for someone (or something) else to act on. It is separate from a GitHub review: each finding in the draft says, in words, whether it is "Selected for GitHub" and whether it is "Selected for the handoff", with its own **Add to handoff** / **In handoff** control beside the **Select** one. Nothing is selected for the handoff by default, the two selections never change each other, a finding already sent to GitHub can still be handed off (and the reverse), and both are kept with the draft across a restart. A local branch review has the handoff selection and commands although it has no forge (and shows no GitHub selection).

**Handoff…** (Ctrl-Alt-E, or the button in the draft's heading) opens the dialog: the selected findings, the format (Markdown, from the bundled plugin `markdown-handoff`; its provider is shown, you need not know it), an optional **requested outcome** (kept with the draft; empty is allowed and the document then says "No outcome was requested: these are observations, not instructions"), and a **preview that is the raw text** that **Copy handoff** puts on the clipboard and **Save handoff…** writes (UTF-8, to a temporary file beside the destination and then renamed, so a failure leaves what was there; the platform's save prompt asks before replacing a file and proposes the document's file name). With nothing selected, Copy and Save are unavailable and the dialog says why. After a copy or save it says only what happened ("Copied to the clipboard.", "Saved to <path>."). Nothing starts an agent, opens a terminal or contacts a service; no publication record is made, no finding is marked sent, and your selection and outcome stay so you can copy again. If a newer revision was announced, the dialog says so; the document still names exactly the revisions being read.

| Keys | Action |
| --- | --- |
| Ctrl-Alt-E | Open the handoff dialog |
| Tab, then Enter or Space | Add or remove a finding in the handoff, in the draft |
| Ctrl-Enter | Copy handoff (also from inside the outcome field, which keeps Tab) |
| Ctrl-Shift-S | Save handoff… |
| Esc | Close; the selection and outcome are kept |

The document holds: what it is (and that preparing it sent, started or assigned nothing); the **repository** (for a pull request: forge, `owner/repo`, number, title, address; for a local review: its name and its remotes, read without changing the repository, with any credential in an address removed; the absolute local path is left out, because it is private to your device and no use to a recipient); the **exact revisions** (full base, head and merge-base ids, their names, which comparison was read, and the one `git diff` that reproduces it); the **requested outcome**; and each **selected observation**: your words exactly as written, quoted line by line so Markdown inside them cannot break the structure for the others, its scope, path (and old path of a rename), line and side, and a numbered snippet of the line and the lines recorded around it in a fence longer than any run of backticks inside. A finding written against other revisions says which; a line that a review update moved says where it was and is; a line that was not found in the current revisions can still be handed off, and the document says plainly that it was written against earlier revisions and was not found in the current ones. The same input always gives the same text.

Never included: unselected or private findings, the GitHub selection and summary, coverage, the publication history, tokens, and your local path.

The format is a plugin contribution (`register_handoff_format`, request `proofread.handoff-request/1`, answer `proofread.handoff-document/1`, at most 512 KiB, printable text, a safe file name), documented in `crates/proofread-extensions/src/handoff.rs` and the header of `plugins/markdown-handoff/main.js`. If more than one format is available, **Change format** in the dialog cycles through them; if none is (plugin off or failed), the dialog says so and your draft is untouched.

## Let a trusted analyzer contribute

An **analyzer** is a plugin that reads the review on screen and adds private findings and coverage marks in the background, so useful local work does not need accepting item by item. It is a **trusted** contribution, not a sandboxed one: a bundled plugin runs without asking, a plugin you installed runs only after you approved it in **Plugins…** (with its trust warning), and installing one means trusting its code with the review data it is given. Disabling it (**Unload**) removes its analyzers and drops any result still pending; what it already wrote stays in your draft, attributed to it by the name it had.

**Starting a run.** Ctrl-Alt-A, or **Analyzers…** in the draft's heading, lists every analyzer the loaded plugins provide, each with a **Run `<title>`** button (Enter runs the one that has the keyboard, or the first). A plugin that is not approved declares nothing, so it is not offered. Nothing runs by itself: opening a review starts no analyzer (a later change may add an opt-in). It works on a local branch review and on a pull request, once the files are shown.

**While it runs** the window stays yours: read, write findings, navigate, update. A quiet status line above the draft says "`<title>`: running in the background." and then what it did: "`<title>`: added 3 findings, marked 2 files reviewed", "`<title>`: nothing to add", "`<title>`: failed: …" (an alert; your draft and the other plugins are untouched; a run nobody answers ends as failed after two minutes), or "`<title>`: result discarded: …". There is no prompt per item.

**What it adds**
- **Findings** go into the same private draft as yours, attributed: "From `<title>` (plugin) · run 2 · private · on this device only · never sent" on its card, and the same words at the start of its row in the draft. They are selected for nothing, for GitHub or for a handoff; you can edit, remove, select and send them like any other. Once you change one's words it also says "Edited by you since `<title>`'s run 2 …": the original attribution stays. A rerun adds nothing twice: a finding whose `key` the analyzer already contributed is the same observation. If it now says something else and you have **not touched** the finding, its words and place are replaced and it is attributed to the newer run ("updated"); if you have, it is left exactly as you have it (see *Updating and withdrawing* below). A finding you removed stays removed.
- **Coverage marks** go through the same rule as every mark, under the analyzer's name: the total reads "4 of 7 files reviewed (1 by you, manually · 1 automatically · 2 by `<title>`)", a row says "reviewed by the plugin `<title>`" with its own symbol (◆, beside your ✓ and the automatic ◉), and the selected file's line says "Reviewed by plugin `<title>` (plugin, run 2) · <time>". A mark by you or by the automatic rule is never replaced or hidden; `u` reverses an analyzer's mark like any other; `r` on a file an analyzer marked makes the mark yours. The change a mark covers is computed by Proofread from the comparison the run started on, so after a review update an identical change stays marked and a changed one needs another look, as for every source.
- **A file you unreviewed stays unreviewed.** When you press `u` on a file that has a mark (whoever made it: you, the automatic rule or an analyzer), analyzers are held off that **change** of the file: a later run that offers the same file does not mark it again, and says "1 file you unreviewed was left unreviewed". On the selected file the coverage line says "⊘ You unreviewed this; analyzers will not mark it · **Allow**". The hold ends when you mark the file yourself (`r`), when you press **Allow** (then the next run may mark it), or when the file's change becomes a different one after **Update review** (a new change has no hold; an identical one keeps it). It is kept with the coverage file (`coverage/<digest>.json`, additive key `holds`, at most 1000, oldest dropped; older files load with none), so it survives a restart. It applies to analyzer marks only: the automatic rule behaves as before.
- **With coverage Off**, findings still arrive, but no mark is recorded or erased and the store is not written; the status says "N coverage marks were not recorded because coverage is off". Turning coverage back on does not bring them back; a later run, with coverage on, marks them.

**Updating and withdrawing.** An analyzer's ordinary update and withdraw operations concern only its own contributions. A finding is *touched* when you edited it, removed it, selected it for GitHub or for a handoff, or it was sent (or an attempt to send it is not confirmed). *Update*: a later run offering the same `key` with other words or another place replaces an untouched finding (the run's record keeps the finding as it was); a touched one is left exactly as you have it, and the run's record notes what the analyzer now says, which Inspect shows beside your version. The same words and place again change nothing. *Withdraw*: a result may list `withdraw` keys; an untouched finding is removed (and the analyzer may contribute that key again later), a touched one is kept and the run says so. Withdrawal is explicit, never inferred from absence, so a failed or partial result deletes nothing. A key the analyzer never contributed (including another plugin's) is refused as an item; the reviewer's own findings can never be reached. One run may update or withdraw at most 25 findings. The status line counts them: "`<title>`: added 1 finding, updated 2 findings, withdrew 1 finding · 3 left as you have them (changed, removed, selected or sent)".

**Inspect and undo a run.** **Plugin runs…** (Ctrl-Alt-I, the button beside **Analyzers…**, or the button in the Analyzers chooser) lists the runs kept with this review, newest first: plugin name and id, run number, when, the outcome, the counts and, if so, "undone on <date>". **Inspect** shows the run: when it ran, on which revisions, and each effect one by one with its state *now*, in words and a symbol: a finding it added, updated or withdrew (what it wrote, and whether it is still as it wrote it, edited by you (both texts shown), removed by you, withdrawn or changed by a later run, selected by you for GitHub or a handoff, "sent to GitHub on <date>" with the record's link, or an attempt that is not confirmed); a coverage mark (still standing as its own, replaced by your own mark, unreviewed by you, replaced by a later run, or for an earlier change of the file after an update); what it left because you had touched it; and what it was refused (broke the contract, coverage was off, files you had unreviewed). A run recorded before effects were kept says "Details of this run were not recorded" and shows only what is still attributed to it.

**Undo run…** (in Inspect) first lists exactly what *will be undone* and what *will be kept*, each kept item with its reason, then asks for one confirmation (it is one action, not one per item). It undoes only what is still attributable to the run and untouched since: a finding it added is removed; an update restores the earlier words and place; a withdrawal puts the finding back as it was (attributed to the run that contributed it); a mark it made that still stands as its own is removed. Everything you touched since (edited, selected, sent, re-marked, unreviewed) and anything a later run changed is kept. For a sent finding the preview and the outcome say, for example, "kept, sent to GitHub on 2024-03-04 16:32 UTC (<link>); undoing a run changes nothing on GitHub": undoing never retracts, edits or deletes anything on GitHub, never reads or changes a publication record, and never selects, submits or exports anything. It works after a restart, after the review was updated (effects are found by attribution, not by the comparison on screen) and when the plugin was disabled (the record carries its name). **While coverage is Off** the run's still-standing marks are removed anyway (undoing is not collecting coverage, and an undone run cannot be undone twice); the preview and the outcome say "Coverage is off" and that you will not see them go until you turn coverage back on. If the draft or the coverage file cannot be written, nothing is half-done silently: the draft is put back exactly as it was, the outcome lists what was and was not undone, and the run stays undoable. The run's record stays, marked undone (when, what was undone, what was kept); a run is undone once.

| Keys | Action |
| --- | --- |
| Ctrl-Alt-I | Plugin runs: list, Inspect, Undo run |
| Tab, Space | Move between and press the dialog's buttons |
| Enter | The dialog's primary action: Inspect the focused (initially the newest) run, open the undo preview, confirm the undo; on Back, Cancel or Close it presses that button |
| Esc | Close the dialog; nothing is undone |

**A late result writes nothing.** A result is written only while the review on screen is still at the comparison the run started on. After **Update review**, a switch between merge base and tip to tip, or another review being opened, it is discarded and the status says so ("result discarded: the review moved to a newer comparison" / "another review was opened" / "the plugin was disabled or unloaded before it answered"). One analyzer failing, answering nothing or answering something invalid costs the draft, the other analyzers' work and the other plugins nothing.

**What an analyzer cannot do** is part of the contract: it has no operation to select a finding for GitHub or a handoff, to choose a verdict, to submit, reply or export, or to touch a finding or mark that is not its own. A run never publishes anything, picks a verdict, or reaches your GitHub account. This is the cooperating-plugin rule of a trusted release, not a defence against hostile code.

**Each run is kept** with the draft (`drafts/<digest>.json`, additive keys `runs`, `next_run`, `contributed`; findings gain `origin` and `edited`): its number within the review, the plugin and its name, when it started and ended, the comparison and revisions, how it ended, and how much it added, kept, refused and marked. At most the newest 50 are kept. Marks keep their run in the coverage file (`by` names the plugin, its name and the run). Each record also keeps its counts of updated, withdrawn and left findings and unreviewed files left alone, what the run did one by one (the finding added; for an update or withdrawal the finding as it was, in full; the marks made; the refusals), and, once undone, what was undone and kept. Bounds: at most 200 itemized effects per run (updates and withdrawals, at most 25, are always itemized; past 200 the rest are counted, and what is still attributed to the run is found and undone by attribution), and only the newest 20 runs keep their itemized effects (older ones say details are not kept). A record written before effects existed loads and says details were not recorded.

**The contract** is `register_analyzer(id, title)` and the native `AnalyzerRunner` element; the request (`proofread.analyzer-request/1`) states the run, the review and its revisions and each changed file with the text the workspace has loaded (a side that is not loaded, binary or over its bound carries none, and says so), and the result (`proofread.analyzer-result/1`) offers findings (comparison, file or line scope, text, a stable `key`), an optional `withdraw` list of keys (absent in every older result, which stays valid under the same schema) and coverage entries. Bounds: 500 files, 256 KiB a side, 4 MiB a request, 100 findings, 100 withdrawals and 1000 marks a result, 8000 characters a finding. A whole result that breaks the contract is refused, and an item that does is refused alone, with the reason shown. It is documented on `crates/proofread-extensions/src/analyzer.rs` and exercised by the runnable example `fixtures/analyzer-plugin` (read its header; clicking its view makes it hold its answers, which is how its tests make a result late).

## What was published

A **published copy** is what GitHub was sent: the exact summary and comments, the verdict, the pull request, the full head and base ids the review was pinned to, the account, and the time. It is a copy kept on this device, apart from your private findings: editing a finding afterwards leaves it exactly as sent (the finding says "Edited since it was sent" and shows the copy that was sent), and removing a finding leaves its record in the history. **Deleting a finding, or anything else in Proofread, retracts nothing on GitHub**; there is no way here to edit, delete or withdraw a published review, and no record can be removed.

- **Where it is kept**: `publications/<digest>.json` beside `drafts/` in the state directory (see "Where your files are kept"), one file per review, keyed by the review (provider and `owner/repo#N`), not by revision, so it survives a review update and the plugin being removed or reinstalled. The file is versioned (format 1) and replaced atomically. A review keeps at most 100 records and 8 MiB; a full history refuses a new attempt rather than drop an old record. A review update never rewrites a record: it keeps the head it was sent against.
- **An unreadable file is not an empty history.** A file that cannot be parsed, is larger than the bound, belongs to another review or was written by a newer Proofread is left exactly as it is and nothing is written over it. The history says why, and submitting from that review is unavailable until the file is moved or repaired (a draft, by contrast, is treated as empty).
- **Before the request leaves**, the attempt is written to the file as pending; when the answer arrives it is settled as *submitted*, *not submitted* (GitHub refused it) or *not confirmed* (no answer). A record is written to disk before you are told the review was submitted. If the attempt cannot be recorded, the review is not sent. If Proofread ends while GitHub holds the answer, the attempt is found pending the next time the review opens and is shown as *not confirmed*.
- **Each finding says where it stands**: "Private: never sent"; "Sent to GitHub on <date> in a review with the verdict Approve, at head <short id> (<path>, line N)" with the review's link (once for every time it was sent); or "Not confirmed: an attempt on <date> got no answer, so it may be on GitHub", with the pull request to check. A sent finding is not selected again by default, across restarts and updates; you can still select it on purpose, and the row, the submission dialog and the preview then say it was already sent on <date> and that sending again posts a second copy (GitHub is not asked to deduplicate). Editing a sent finding does not select it.
- **The publication history** (Ctrl-Alt-H) lists every attempt, newest first: its time, destination, account, verdict, full head and base, link, summary and each comment exactly as sent. Each row opens with a symbol and words, never colour alone: "✓ Sent to GitHub", "✗ Not submitted" (with GitHub's message), "? Not confirmed". A verdict sent with no findings is in it too.
- **Settling a not-confirmed attempt is your decision**, after you check the pull request: **It is on GitHub** records it as sent *by you* ("recorded by you, not confirmed by GitHub", with no review id), and its findings stop being selected; **It is not on GitHub** records it as not submitted. Proofread never settles it by guessing. While it is not confirmed its findings are not treated as sent and are never sent again by themselves: submitting says an earlier attempt may have reached GitHub and to check the pull request first.
- Replies in a GitHub thread are not recorded here: a posted reply appears in the thread from GitHub's own answer, as before.
- **A reply that got no answer is never shown as plainly unsent.** Before a confirmed reply leaves, Proofread writes next to its private text (`drafts/<digest>.replies.json`, format 2 only while one exists) when it was sent, as which account and the exact text. If the forge answers it, the attempt is cleared (posted, or refused: the text stays an ordinary unsent reply). If no answer arrives, or Proofread ends first, the thread says "Sent, not confirmed: it may already be on GitHub", in the same session and after a restart, with a hint when the thread already holds a comment by that account with exactly that text. Sending again shows that warning in the confirmation. Three ways out, none of which sends anything: **It is on GitHub** releases the private text, **It is not on GitHub** makes it an ordinary unsent reply again, **Discard** removes it. If the attempt cannot be written, the reply is not sent.

A review is one `POST /repos/{owner}/{repo}/pulls/{n}/reviews` with `commit_id` (the pinned head), `event` (`COMMENT`, `APPROVE` or `REQUEST_CHANGES`), `body` and `comments` (`path`, `line`, `side`, `body`). The host sends it with the account's token; the plugin never sees the token. A review carries at most 100 selected findings and 256 KiB of your own words, and the request at most 512 KiB.

## Verify

Run the same commands as CI from the checkout (or just the recipes if already in the shell):

```sh
nix develop -c just check  # Rust formatting and Clippy, including test targets
nix develop -c just test   # workspace tests
```

For a shorter edit loop, select the relevant Cargo target; for example:

```sh
nix develop -c cargo test --locked -p proofread --test navigation
```

Before a release, run `nix build` to build the wrapped desktop package. The GitHub Actions workflow also runs this on `v*` tags and manual dispatch. See [AGENTS.md](AGENTS.md) for the change-to-test map.
