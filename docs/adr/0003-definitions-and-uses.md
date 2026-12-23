# 3. A definition opens under its line, uses are a list, and an unchanged file covers the diff

Status: accepted. Builds on [0001](0001-window-regions.md): no region is added, and the list column gets a tab that comes and goes.

Asking about a name while reading a change has two answers, and each goes where that kind of thing already is.

- **The definition is a card under the line** it was asked from, where findings and threads are. The line stays in place, and closing the card leaves the diff as it was.
- **The uses are a tab of the list column**, beside the files, the findings and the commits. It is there from the moment uses are asked for until it is closed, and it is not saved with the review. Uses in the files of the review come first, then those elsewhere, then the tests.

Going to a line that is in the diff scrolls the diff to it. Any other file opens **over the diff, in the main area**, with a Back button. It is not a place: the title bar goes on naming the review, the lists stay, and the file has no marks, findings or place in "files read". Choosing anything in the lists closes it. Back and forward go through the lines and files that were gone to, in this window only.

What is asked is always asked of one revision: the side of the diff that the name is on, never the checkout. A removed line is looked up in the code before the change.

## Why

- Most questions about a name are answered by a few lines of its definition. A jump for each would lose the place in the diff, which is what a review is read by.
- A list of uses is gone through one by one, with the code beside it. That is what the list column does, and a panel at the bottom would have been a fifth region for one question.
- A permanent tab would be empty in nearly every review. One that remains after a restart would list lines of a revision that may have been replaced.
- If an unchanged file were a place in the path, leaving it and leaving the review would look alike, and reading it would seem to be part of the review.
- The checkout is often on another branch than the review, or has edits in it, and a pull request may have no checkout at all. An answer from it could be about code that the review does not have.
