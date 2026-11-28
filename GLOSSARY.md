# Proofread

Proofread is a workspace for examining changes and sharing selected findings with people or agents.

## Language

**Review**:
The subject being examined, such as a proposed branch change, together with the comparisons it offers. Two reviewers examining the same pull request open the same review.

**Review draft**:
One reviewer’s private working collection of findings about a review. Sharing a finding does not remove the private original or turn it into the published copy.

**Finding**:
An observation about the change under review. It need not identify a defect or refer to a specific line.

**Review update**:
The reviewer's explicit move of a review from the revisions it is pinned to, to the newer ones its branch or pull request has. A review never moves by itself: a newer revision is announced, and the review on screen stays what it was until the reviewer updates. Every finding survives an update.

**Unmatched finding**:
A line finding whose line could not be found with certainty in the updated review. It stays a line finding, labelled, with the revisions, path, line and text it was written on; the reviewer keeps it, places it on a line they choose, or removes it. It is never turned into a file or comparison finding on its own.

**Reviewed**:
A file-level coverage mark for the particular change shown to the reviewer. Its source is the reviewer, Proofread’s automatic navigation rule, or a named plugin; the total includes all three and implies neither personal inspection nor approval. A mark is carried across a review update only for an identical change (before and after paths, contents and modes); otherwise it is an earlier mark.

**Needs another look**:
A file the reviewer or the automatic rule had marked Reviewed whose change after a review update is different from the marked one: a rename, a changed final content, a changed baseline under an identical final file, or a changed mode. It counts as not reviewed, keeps the earlier mark inspectable, and counts again if the change returns to the marked one.

**Selection**:
The reviewer's choice of which findings go to one destination, such as a GitHub review. Each destination has its own selection, saved with the draft; a new finding is selected for none, and choosing a finding for a destination copies nothing out of the draft. A line finding that is unmatched cannot be selected for a forge review, because it has no line to be published on.

**Submission**:
The one GitHub review a reviewer sends from a pull request: the selected findings, a summary and a verdict, attached to the head the review is pinned to. It is previewed from the prepared request, sent only after confirmation, and paused when the pull request has moved. A failed or uncertain submission is never shown as sent.

**Verdict**:
The reviewer’s explicit choice to comment, approve, or request changes when submitting a GitHub review. It is distinct from both file coverage and the findings selected for publication.

**Plugin run**:
One execution of a plugin’s task. Its contributions can be inspected and undone together without reversing later human edits or retracting published feedback.

**Agent handoff**:
A self-contained set of selected findings and the context an agent needs to act on them. Preparing a handoff is distinct from dispatching work to an agent.
