# 2. The title bar is the way around; the sidebar is the repository

Status: accepted. Amends [0001](0001-window-regions.md): the sidebar no longer lists reviews.

The title bar says where you are as one path, read left to right: the repository, where in it (the branch checked out, or its pull requests), and the review. The path names the review in full, so the review's own header does not repeat it. The repository and the review are buttons, and a name goes to its place: the repository's name leaves a review for the repository's history, and the review's name returns to the review. Only the place on screen is in the full text colour. When room runs out, the middle of the path goes first, then the repository keeps only its icon, and the review's name shortens last.

The path ends with the only control that opens a list of places, the **review picker**. It is the one place where reviews are found and started and repositories are switched, in five groups:

- **Needs you**: reviews whose branch moved, and pull requests that ask for your review.
- **Started**: the reviews you opened.
- **Other branches, by last change**.
- **Start a review**: a pull request by its address, or any two branches.
- **Repositories**: the ones visited, a remote one, or a folder to browse to.

Switch review and Switch repository are two keys for this picker; each opens it with its own groups first. What is typed and matches nothing is opened: a path as a repository, a link as a pull request.

The sidebar keeps a single purpose: choosing which of the repository's histories the list column shows.

Each review is described by one word for where it stands (Updated, Requested, Drafting, Sent, Seen), never by how many files carry a mark. Marking files stays in the review as a help, drawn quietly, with no total until something is marked.

## Why

- The sidebar had become two things: a scope chooser for the repository, and a list of reviews with its own buttons. Opening a review collapses the sidebar, so the reviews were out of sight exactly when you wanted to switch between them.
- Leaving a review needed a **Close** button in the review's own header row, beside a title-bar name that already returned to the review. Two ways in and a third way out made the path unclear. A name that goes to its place, read left to right, is the pattern editors and Git clients use for project and branch.
- Most reviews are not read file by file to the end. A count such as "3 of 9" in every list made partial coverage look like unfinished work. Whether a review is waiting on you is what tells you which one to open next.
- The repository and the review first had a picker each, with a chevron beside each name. Two similar chevrons a few pixels apart made the reader work out which list held what they wanted, and starting a review in another repository needed both.
