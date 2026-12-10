# 1. The window is a sidebar, a list column and a main area

Status: accepted

The window has a title bar, a repository sidebar, one list column and the main area, plus a panel down the right side only while finishing a review; each region keeps one purpose in every state of the application, and there is no bottom panel. The sidebar navigates and filters the repository (clicking a branch reveals its tip in the whole graph the list column shows, and its eyes hide refs from that graph; it does not choose a scope), the list column lists what is being chosen from (commits, and in a review its files), and the main area shows the thing chosen. A review adds one header row between the title bar and the regions, which names it and carries its commands; it is not a region and holds nothing the regions show.

## Options considered

- **A GitHub-style page.** One scrolling page per pull request, with the files and conversation in tabs. It reads well for a single pull request, but it has no place for a repository's own history, branches and worktrees, so the first screen could not say what is waiting for review or what is in progress. Rejected.
- **An editor-style workspace.** Dockable panes the reviewer arranges. It lets a pane be anything at any time, which is the problem it was meant to cure: the left pane used to be history, then changed files, then a file's history, and the right pane a generic "Details". Rejected for the same reason.
- **Sidebar, list column and main area, with a bottom inspector** (an earlier direction). Sharing a review did not fit in a bottom strip: it took about half the window's height, left eleven lines of code and clipped its own preview, and Findings and Threads are long lists that do not suit a short strip. Its one justification, a table with a column per destination, went away when selection moved to the finish step. Rejected.
- **Sidebar, list column and main area, with a full-height panel on the right while finishing** (chosen). It reads like other Git interfaces, keeps the diff's width, and leaves the diff and the list column usable beside the finish panel.
