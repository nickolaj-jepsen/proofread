# Proofread

Proofread is a workspace for examining changes and sharing selected findings with people or agents.

## Language

**Review**:
The subject being examined, such as a proposed branch change, together with the comparisons it offers. Two reviewers examining the same pull request open the same review.

**Review in progress**:
A review that has a finding or a mark on this device. The window shows one review at a time; the sidebar and the title bar's switcher list the reviews in progress, most recently touched first, each with its coverage total, and choosing one replaces the window's review at the revisions it was pinned to. A review that cannot be reopened stays listed with the reason, and its findings stay readable.

**Waiting for your review**:
The sidebar's first section: the open pull requests whose review is requested from the connected account, for the open repository's forge remote, read through the forge provider's `list` operation. A pull request that already has a review in progress is shown under Reviews in progress, not in both.

**Review draft**:
One reviewer’s private working collection of findings about a review. Sharing a finding does not remove the private original or turn it into the published copy.

**Finding**:
An observation about the change under review. It need not identify a defect or refer to a specific line.

**Finding card**:
A finding as the diff shows it: under its line, under its file's header, or pinned above the first file for the whole change. It shows the words in full, whose they are ("Your finding", or "From the plugin Test gaps, run 2", with "Edited by you since …" after the reviewer changed a plugin's words) and where the finding stands in words ("Not sent", "On GitHub since 26 Nov 2026" with a link, "Not confirmed"). It has an Edit control (`e`) and a menu with Remove and every finding action a loaded plugin provides. It has no destination and no notice that the finding is private.

**Findings tab**:
The tab of the list column that lists every finding of the draft, whole-change findings first and then in the order the files are read, each with its place, the first lines of its words and where it stands, and a row for words still being written or kept ("Writing now"). Choosing a finding takes the diff to its card; `f` goes to the next one. A finding whose file has left the review is listed here though the diff has nothing to show it under, and offers keep, place and remove.

**Composer**:
The editor in which a finding is written, placed in the diff under the selected line (under the file's header for a file, in a strip above the diff for the whole change) so the code stays on screen. It has a switch for what the finding is about (the line, the file, the whole change) that moves the typed text with it, a save button, and a separate Discard. Esc closes it and keeps the text, which is held with the draft by the place it was written at, offered again when a composer opens there, marked as waiting at that place, and kept across a restart; only Discard removes it. It has no destination and no notice that the finding is private.

**Review update**:
The reviewer's explicit move of a review from the revisions it is pinned to, to the newer ones its branch or pull request has. A review never moves by itself: a newer revision is announced as a chip in the review header, which stays until the review is updated, and the review on screen stays what it was until the reviewer updates. Every finding survives an update.

**Unmatched finding**:
A line finding whose line could not be found with certainty in the updated review. It stays a line finding, labelled, with the revisions, path, line and text it was written on; the reviewer keeps it, places it on a line they choose, or removes it. It is never turned into a file or comparison finding on its own.

**Reviewed**:
A file-level coverage mark for the particular change shown to the reviewer. Its source is the reviewer, Proofread’s automatic navigation rule, or a named plugin's run; the total includes all three and says which made each mark, and implies neither personal inspection nor approval. Marking a file Reviewed collapses it in the scroll to its header, which says who marked it and opens the file again without removing the mark; a file that needs another look is never collapsed. Coverage that is Off records no mark from any source and shows none: no total, no Reviewed control, no collapse. The mode (Manual, Automatic, Off) is the reviewer's preference, read from the preferences document, and has no control in a review. A mark is carried across a review update only for an identical change (before and after paths, contents and modes); otherwise it is an earlier mark.

**Needs another look**:
A file the reviewer or the automatic rule had marked Reviewed whose change after a review update is different from the marked one: a rename, a changed final content, a changed baseline under an identical final file, or a changed mode. It counts as not reviewed, keeps the earlier mark inspectable, and counts again if the change returns to the marked one.

**Share**:
The step in which the reviewer picks one destination for a review's findings and settles the selection for it. Sharing with a forge ends in a submission; sharing with an agent ends in a handoff that is copied or saved.

**Selection**:
The reviewer's choice, made when sharing, of which findings go to one destination, such as a GitHub review. It starts as every finding not already sent there, the reviewer leaves findings out, and each destination keeps its own with the draft; choosing a finding copies nothing out of the draft. A line finding that is unmatched cannot be selected for a forge review, because it has no line to be published on, but it can be selected for an agent handoff, which quotes what it was written on.

**Submission**:
The one GitHub review a reviewer sends from a pull request: the selected findings, a summary and a verdict, attached to the head the review is pinned to. It is shown in the Finish review panel from the prepared request, sent only when the reviewer presses the send button, and paused when the pull request has moved. A failed or uncertain submission is never shown as sent.

**Published copy**:
What a submission actually sent, kept as a record on this device: the exact summary and comments, the verdict, the pull request, the revisions it was attached to, the account and the time. It is separate from the private finding it came from, so editing or removing the finding leaves it as sent. Deleting a finding or a record retracts nothing on GitHub.

**Publication history**:
The list of a review's submission attempts and what became of each: submitted, not submitted, or not confirmed. A finding is "sent" only when an attempt that carried it is confirmed.

**Not confirmed**:
An attempt to submit whose outcome is not known: no answer arrived, or Proofread ended while GitHub held it. It may be on GitHub, so its findings are not treated as sent and are not sent again by themselves. Only the reviewer settles it, after checking the pull request: "It is on GitHub" records it as sent by the reviewer, "It is not on GitHub" records it as not submitted.

**Not-confirmed reply**:
A reply the reviewer confirmed sending in a thread whose outcome is not known. It is kept with its text across restarts, shown as "sent, not confirmed: it may already be on" the forge, and settled only by the reviewer (it is there, it is not there, or discard); sending it again shows the warning first.

**Thread**:
A conversation on the forge attached to a line or a file of the review. It belongs to the forge, not to the review draft, and the reviewer answers it with a reply.
_Avoid_: Discussion

**Private original**:
The finding as the reviewer wrote it, which stays on this device even after a copy of it was sent. The sent copy is a published copy; editing or removing the original never changes it.

**Verdict**:
The reviewer’s explicit choice to comment, approve, or request changes when submitting a GitHub review. It is distinct from both file coverage and the findings selected for publication.

**Plugin run**:
One execution of a plugin’s task. Its contributions can be inspected and undone together without reversing later human edits or retracting published feedback.

**Touched finding**:
A contributed finding the reviewer has made theirs: they edited it, removed it, or it was sent (or an attempt is not confirmed). A later run never overwrites or withdraws it, and Undo run keeps it.

**Unreview hold**:
What remains after the reviewer unreviews a file: analyzers may not mark that change of the file again until the reviewer marks it, allows analyzers, or the file's change becomes a different one.

**Undo run**:
Reversing together every effect of one plugin run that is still attributable to it and untouched since, after showing what will be undone and what kept. It never changes anything already sent to GitHub.

**Analyzer**:
A trusted plugin contribution that reads the review on screen and, in the background, adds findings and coverage marks to it. The reviewer starts it; it never selects, sends or chooses a verdict. What it adds is private to the reviewer and attributed to it and its run. A result for a comparison the review has moved past is discarded.

**Contributed finding**:
A finding an analyzer added, as opposed to one the reviewer wrote. It says which plugin (by the name it had then) and which run, and keeps that when the reviewer edits its words, which it then says too.

**Agent handoff**:
A self-contained set of selected findings and the context an agent needs to act on them. Preparing a handoff is distinct from dispatching work to an agent: copying or saving one launches nothing and records no delivery. It has its own selection and its own requested outcome, and is formatted by a handoff-format plugin from the selected findings only.

**File filter**:
A plugin contribution that narrows which changed files a branch review's file list shows. The reviewer chooses it from a control at the head of the Files tab that reads "Show: all" while no filter is on, so it is not confused with the diff's Continuous switch; in its chooser "All files" is always first and each filter is named with its provider. It only chooses what is listed: the review's coverage total, findings, selections and draft are about every file, and the list says what the hidden files add up to. When its plugin goes away or fails the list returns to every file.

**Finding action**:
A plugin contribution the reviewer invokes on one finding, from the menu of its card. The plugin is told about that finding and the review's identity, and answers with one inert effect from a closed set that Proofread applies itself: suggest text (the finding's composer opens with the words; nothing changes until the reviewer saves) or copy text (to the clipboard). It cannot select, send, export, mark coverage, update the review or create or remove a finding.

**Provider**:
The plugin that supplies a contribution, named wherever the contribution is offered ("Tests only · from Example review tools (plugin)").
