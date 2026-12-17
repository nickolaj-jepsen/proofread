# 2. The title bar is the way around; the sidebar is the repository

Status: accepted. Amends [0001](0001-window-regions.md): the sidebar no longer lists reviews.

The title bar says where you are as two places, the repository and the review in it. A folder and a document identify the places; only the current name is highlighted. A short divider separates each name from its picker. The name goes to the place: the repository's name leaves a review for the repository's history, and the review's name returns to the review. The chevron beside a name is the only thing that opens a list: the repository's lists repositories, and the review's opens the **review picker**. The review picker is the one place where reviews are found and started, in four groups:

- **Needs you**: reviews whose branch moved, and pull requests that ask for your review.
- **Started**: the reviews you opened.
- **Other branches, by last change**.
- **Start a review**: a pull request by its address, or any two branches.

The sidebar keeps a single purpose: choosing which of the repository's histories the list column shows.

Each review is described by one word for where it stands (Updated, Requested, Drafting, Sent, Seen), never by how many files carry a mark. Marking files stays in the review as a help, drawn quietly, with no total until something is marked.

## Why

- The sidebar had become two things: a scope chooser for the repository, and a list of reviews with its own buttons. Opening a review collapses the sidebar, so the reviews were out of sight exactly when you wanted to switch between them.
- Leaving a review needed a **Close** button in the review's own header row, beside a title-bar name that already returned to the review. Two ways in and a third way out made the path unclear. A name that goes to its place, read left to right, is the pattern editors and Git clients use for project and branch.
- Most reviews are not read file by file to the end. A count such as "3 of 9" in every list made partial coverage look like unfinished work. Whether a review is waiting on you is what tells you which one to open next.
