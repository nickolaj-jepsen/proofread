# Proofread

Proofread is a workspace for examining changes and sharing selected findings with people or agents.

## Language

**Review**:
The subject being examined, such as a proposed branch change, together with the comparisons it offers. Two reviewers examining the same pull request open the same review.

**Review draft**:
One reviewer’s private working collection of findings about a review. Sharing a finding does not remove the private original or turn it into the published copy.

**Finding**:
An observation about the change under review. It need not identify a defect or refer to a specific line.

**Reviewed**:
A file-level coverage mark for the particular change shown to the reviewer. Its source is the reviewer, Proofread’s automatic navigation rule, or a named plugin; the total includes all three and implies neither personal inspection nor approval.

**Verdict**:
The reviewer’s explicit choice to comment, approve, or request changes when submitting a GitHub review. It is distinct from both file coverage and the findings selected for publication.

**Plugin run**:
One execution of a plugin’s task. Its contributions can be inspected and undone together without reversing later human edits or retracting published feedback.

**Agent handoff**:
A self-contained set of selected findings and the context an agent needs to act on them. Preparing a handoff is distinct from dispatching work to an agent.
