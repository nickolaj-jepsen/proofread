# 3. A definition opens under its line, and the lists of definitions and uses open over the review

Status: accepted. Builds on [0001](0001-window-regions.md): no region is added.

Asking about a name while reading a change is answered in two steps.

- **First a card under the line** it was asked from, where findings and threads are. The line stays in place, and closing the card leaves the diff as it was.
- **From there an overlay**, with a list on the left and the file of the chosen row on the right. It lists the definitions or the uses, whichever was asked for, and goes from one to the other. Uses in the files of the review come first, then those elsewhere, then the tests.

Moving in the list shows each file at its line, whether the review changes it or not. Where the diff has the line, it can be shown there, which closes the overlay. Going back opens the list again as it was. Names in the file beside the list can be asked about too, with a way back to the list before.

The overlay is not a place: the title bar goes on naming the review, and what is read in it has no marks, findings or place in "files read". Closing it leaves the diff where it was.

What is asked is always asked of one revision: the side of the diff that the name is on, never the checkout. A removed line is looked up in the code before the change.

## Why

- Most questions about a name are answered by a few lines of its definition. A jump for each would lose the place in the diff, which is what a review is read by.
- A list of uses is gone through one by one with the code beside it. The first version had the list in the list column and opened files over the diff. That took the place of the files of the review, and going through the uses moved the diff.
- One surface for both lists: what can be done in the list of uses can be done in that of definitions.
- The checkout is often on another branch than the review, or has edits in it, and a pull request may have no checkout at all. An answer from it could be about code that the review does not have.
