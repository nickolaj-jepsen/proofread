# Forge providers

**Purpose.** A forge provider supplies reviews from a forge (GitHub, a self-hosted forge, anything with an address): it opens a review from a link the reviewer typed, and optionally reads its threads, lists its commits, prepares a reply, says where the review is now, and prepares a submission. Proofread shows the review in its own history and detail regions; there is no forge-specific view. The bundled GitHub plugin is a provider like any other.

**Registration and element.**

```js
import { ForgeReviews } from "proofread-native";
import { register_forge_provider } from "proofread";

this.token = register_forge_provider("my-forge", "My forge", {
  operations: ["open", "threads", "reply", "revisions", "commits", "submit"],
  verdicts: ["comment", "approve", "request-changes"],
  hosts: ["forge.example.com"],
  api: "https://api.forge.example.com",
});
// in render():
new ForgeReviews("my-forge", this.token, this.provide);
```

`register_forge_provider(id, title, options?)` returns the load token the element needs. `id` is the provider's identity (at most 64 lowercase letters, digits, `.`, `-` or `_`, starting with a letter or digit: it also names the provider's account, and two ids that differ only in case would share an account file on some systems, so an id with any other character, an uppercase letter included, is refused; so is a Windows device name, `con`, `prn`, `aux`, `nul`, `com1` to `com9` or `lpt1` to `lpt9`, alone or followed by a `.`, because a file of that name is the device), `title` is what the reviewer reads (at most 64 printable characters). A plugin may declare at most two providers; a provider id another plugin already declared is refused. The options object accepts only these keys; any other is refused:

| Option | Type | Meaning |
| --- | --- | --- |
| `operations` | array of `list`, `open`, `threads`, `reply`, `revisions`, `commits`, `submit` | The operations the provider supports; when omitted, only `list`. The host never asks for one that is not declared |
| `source` | boolean | Default `true`: the provider's `list` is also a source the reviewer browses ("Source: <provider>"). `false` for a provider that lists only the reviews waiting in a repository, so it is not offered as a source |
| `verdicts` | array of `comment`, `approve`, `request-changes` | Required for a provider that declares `submit` (registration fails without it): the verdicts it takes. A verdict not listed is shown as not offered |
| `hosts` | array of strings | At most 4 plain host names (at most 100 characters of letters, digits, `.`, `-`) the provider opens links from (lower-cased) |
| `api` | string | The `https://` address (at most 200 characters, no whitespace) its reads and writes go to. A host decision can override it; a provider that only answers with data of its own, like the example, needs none. An account is connected for the origin (scheme, host and port) of this address, or of the override, as it is when the reviewer connects; the host sends the account's token only to that origin, so a provider whose address is another (or a plugin that declares a connected provider's id with an address of its own) gets no token until the reviewer connects again. A provider that has no address cannot have an account |

The element is `ForgeReviews(provider, token, provide)`. `provide` is called with `(generation, provider, operationJson, responsesJson, cx)`: the request's generation, the provider id, the operation as JSON text, and the responses to the reads the provider asked for so far, as JSON text. It returns one answer object, or `null` while it is not ready (the host asks again when the plugin's view renders).

**Manifest.** No capabilities. A provider never reaches the network and never holds a credential. An example needs `"capabilities": {}` or `{"storage": false}`.

## The operation

`operationJson` is one of:

| `kind` | Fields | When |
| --- | --- | --- |
| `list` | none, or `repository` | Without `repository`, the reviewer browses the provider's source (declare `list`). With `repository`, the host asks for the reviews of that repository whose review is requested from the connected account: the sidebar's "Waiting for your review". `repository` is the repository's web address (`https://host/owner/name`) which the host derived from a remote of the open repository **with any user name or password removed**: a credential in a remote is never shown or sent. A provider answers a `list` with `repository` with `proofread.forge-waiting/1` and one without with `proofread.forge-reviews/2`; a provider that is not a source (`source: false`) is never asked the second |
| `open` | `url`, and `pinned: {base, head}` when the reviewer already read the review at those revisions | The reviewer typed a link, resumed a review, or updated one |
| `threads` | `url` | Reading the discussion of an opened review |
| `reply` | `url`, `thread` (the root comment id), `text` (the reviewer's own words) | The reviewer asked to prepare a reply |
| `written` | `url`, `thread` | After the host sent a confirmed reply |
| `revisions` | `url` | Asking where the review is now |
| `commits` | `url`, and `pinned: {base, head}` when the review names its revisions | The reviewer opened the commits of a pull request (read when first wanted, again on retry, and again after an update when they were being read) |
| `submit` | `url`, `base`, `head`, `verdict`, `summary`, `findings: [{id, kind: "comparison" \| "file" \| "line", path?, side?, line?, text}]` | The reviewer asked to prepare a submission; only the findings selected for the forge are carried |
| `submitted` | `url` | After the host sent a confirmed submission |

`responsesJson` is an array of `{id, status, authenticated, utf8, size, link, text}` for the reads the host made on the provider's behalf. `text` is present only for a response the provider asked for as text; file content is referred to by response id and never crosses into the script. The `Link` header of a response is `link`, so a provider can follow pages.

## Answers

Every answer is an object with `schema`, `request` (the generation, echoed) and `provider` (the provider id, echoed). Unknown fields are refused. One of:

**`proofread.forge-fetch/1`** asks the host to read. Extra field `requests`: 1 to 128 objects `{id, path, accept?, body?}`. `id` is a token (at most 64 characters of letters, digits, `-`, `_`, `.`, `:`) not reused in the answer; `path` is origin-relative (a single leading `/`, at most 2048 characters, no whitespace, controls, `\`, `#`, `@`, or `..` segment); `accept` is an optional plain media type; `body` is `"text"` (default) or `"content"`. Only reads are expressible. The host resolves each path against the API address, attaches the connected account's credential if there is one, performs the reads (at most 6 rounds per request, 2 MiB per response) and calls `provide` again with the responses.

**`proofread.forge-failure/1`** says why the provider cannot supply the answer. Extra fields `kind` (`account-required`, `account-rejected`, `not-found`, `unavailable`, `too-large` or `failed`) and `message` (at most 600 characters). The workspace states it in its own words; the account kinds lead to the account dialog. `too-large` says a review has more files than a review can carry or than the forge lists, so it cannot be opened in full: the message should say what the limit is and how many files the review has, and the workspace shows it as its own state (not a generic failure) with a way to open another.

**`proofread.forge-reviews/2`** (for `list` and `open`) carries `reviews`, at most 16:

```text
{ id, title, context, description?, revisions?, comparisons: [ comparison ] }
comparison = { id, original: { id, label }, modified: { id, label }, files: [ file ],
               later?: { original, modified, accept? }, files_note?: string }                // at most 8 comparisons, 300 files
file       = { path, original_path?, original_mode?, modified_mode?,
               original: side | null, modified: side | null }                                // at least one side
           | [ path, original_path | null, original: later | null, modified: later | null ]   // a compact row
later      = [ mode | null, identity ]                                                       // a side read when its file opens
side       = { response: "<id of a content response>" }                                   // read by the host
           | { media, schema, encoding: "base64", bytes: "<canonical padded base64>" }    // inline content
revisions  = [ { role, name, id } ]                                                        // at most 6
```

`original_mode` and `modified_mode` are optional: the file's mode on that side as one to eight octal digits (`"100644"`, `"100755"`), allowed only for a side the file has. They are the same facts a local review gets from Git. A file whose two sides carry different modes over equal content is shown as a mode-only change ("Mode changed 100644 → 100755 (now executable), content unchanged"), and a coverage mark does not carry across a mode change. A provider that omits them (every provider written before they existed) leaves modes *not known*: the host invents no mode change, the review header says "File modes are not known for this review, so a mode-only change cannot be identified", a file with no changed lines is captioned "No lines changed · file modes not known", and marks carry on paths and contents only (the update summary says so). Modes count as known for a comparison only when every side of every file declares one; a provider that could read only some should declare none.

**Compact rows and sides read later.** The script runtime returns at most 4096 values and 1024 object keys in one answer, so a review of hundreds of files cannot spend an object and several keys on each file, and cannot have a read for every side before it opens. A comparison may therefore list a file as a row, `[path, original_path, original, modified]`, whose sides are `null` (the file has no such side) or `[mode, identity]`: the side's mode (`null` when unknown) and `identity`, the forge's own name for that exact content (at most 128 identity characters), which is required because nothing of the content is loaded. A row's sides are *read later*: the comparison carries `later: {original, modified, accept?}`, one path template for each side in which `{path}` (exactly once) stands for the side's path, percent-encoded segment by segment (the original side's path is `original_path` when the file has one). Each template, once filled in, is an origin-relative fetch path with the rules of the fetch above. Nothing is read when the review opens: the host reads the two sides of a file, with the account's credential, only when the reviewer opens that file, and the review then holds its content like any other. A file that cannot be read stays listed, says why and is not asked for again. A review that lists some files as rows and some as objects is allowed; a provider reads a small review in full (objects, with `response` sides) and lists a large one as rows. Identities make coverage and mode-only detection (`equal identities, different modes`) work without the content; equal identities are the same content.

`files_note` is an optional note (one line, at most 300 characters) in the provider's own words on how complete the comparison's file list is: a forge that lists at most so many files says its list may have been cut off. The workspace shows it beside the files (in the review's header), as a status, never as the refusal of a review that is too large to open.

The bundled GitHub provider reads GitHub's comparison once, `compare/{base}...{head}?per_page=100`. GitHub documents that `per_page` and `page` page a comparison's *commits*, that its changed files are only on the first page and number at most 300 for the whole comparison, and that there is no flag when it cut them; so the provider takes every file from that first page and follows no later page for files. It finds truncation from the pull request's own `changed_files` (a count for the pull request's current head against its base): when the revisions read are the pull request's current ones and the count is larger than the files received, the review fails with `too-large`, naming both numbers; when exactly 300 files arrive and the true count cannot be known (the read head is no longer the current one), the review opens with a `files_note` saying the list may be cut off at 300. A pull request of up to 40 files is read in full; a larger one is listed as rows and read file by file. A pull request over 300 files fails with `too-large`, naming the limit and its file count. File modes come from Git trees: `git/trees/{sha}:{directory}` per directory (a form the documentation does not describe), and when that answers 404 or 422 the documented `git/trees/{sha}?recursive=1`, before the modes are declared unknown.

Bounds: ids (review, comparison, snapshot) at most 160 characters after the host namespaces them, titles 120, context 200, snapshot labels 120, description 8000, paths 200, revision role 24, name 120, id 64, at most 512 KiB of content in all. A side over 256 KiB is described as not loaded with its real size. `media: "text/plain"` with `schema: "text/plain"` is text; any other pair is an opaque artifact that a comparison tool may be offered. Revision roles `Base` and `Head` are what findings, the handoff and submission name; `Merge base` is optional. A forge review is read at exactly the revisions the answer pins.

**`proofread.forge-threads/1`** (for `threads`): `threads: [{root, location, comments}]`, `conversation: [{kind, state?, id, author, created_at, body, url?}]` and `truncated: {threads, conversation, summaries}`. `location` is `{kind: "file", path}` or `{kind: "line", path, current, original}` where an anchor is `{side: "original" | "modified", line, revision}` and `current` is `null` when the forge no longer places the thread on a line. A comment is `{id, author, created_at, body, url?}` (body at most 8000 characters). Text is shown exactly as written, never interpreted.

**`proofread.forge-waiting/1`** (for `list` with a `repository`): `waiting`, at most 50 rows, each `[url, number, title, author]`: the pull request's web address (an `http` or `https` address of at most 300 characters, no whitespace and no user name or password, unique in the list: it is what the reviewer opens), its number (a whole number from 1), its title (one printable line of 1 to 200 characters) and its author's login (1 to 100 printable characters). A row, not an object, because the script runtime returns at most 4096 values and 1024 object keys in one answer. An empty list is the real answer "none waiting". The host makes the provider's reads with the connected account's credential; a provider that finds the reads unauthenticated answers `forge-failure/1` with `account-required`, which the sidebar shows as "no account connected" with a way to connect one. The bundled GitHub provider declares `source: false` and reads one search, `search/issues?q=is:pr is:open review-requested:@me repo:{owner}/{name}&per_page=50` (GitHub's most recently updated first), and lists what it returns; a repository address that does not name `owner/name` on a GitHub host is answered with `failed`.

**`proofread.forge-write/1`** (for `reply` and `submit`) describes exactly one write: `write: {method: "POST", path, body, accept?, destination, account?}`. `path` is origin-relative with no query; `body` is a JSON object (at most 20 000 characters for a reply, 512 KiB for a submission); `destination` says where it goes (at most 300 characters). For a reply, the reviewer's `text` must appear unchanged in `body`. For a submission, `body` is the review request `{commit_id, event: "COMMENT" | "APPROVE" | "REQUEST_CHANGES", body?, comments?: [{path, line, side: "LEFT" | "RIGHT", body}]}`. The host refuses it unless the commit is the pinned head, the event is the chosen verdict, every selected line finding is exactly one comment at its path, line and side with its words unchanged and no other comment exists, and the review body carries the summary and every comparison and file finding unchanged.

**`proofread.forge-comment/1`** (after a reply the host sent): `comment`, the created comment, shaped like a thread comment.

**`proofread.forge-revisions/1`** (for `revisions`): `base: {name, id}` and `head: {name, id}`, where the review is now. It changes nothing on screen.

**`proofread.forge-commits/1`** (for `commits`): `commits`, `truncated` and optionally `total`. `commits` is at most 300 rows, **oldest to newest**, each row `[id, parents, subject, message, author, authored_at, url]`: the commit's full id (an identity, at most 64 characters, unique in the list); `parents`, at most 8 full ids; `subject`, one printable line of 1 to 300 characters (the first line of the message); `message`, the whole message as written (at most 8000 characters, 400 000 in all; text shown exactly as written, never interpreted); `author`, a name of 1 to 100 printable characters; `authored_at`, the forge's own time text (1 to 40 printable characters, shown as given); `url`, a web link with no whitespace (at most 300 characters) or `null`. A row, not an object, because the script runtime returns at most 4096 values and 1024 object keys in one answer. `truncated` says the provider cut its list off at a bound of its own (the list is then a prefix of the oldest commits), and `total`, when the provider knows it, is how many commits the review has in all (a whole number of at least the rows given). The commits are those of the revisions in `pinned`, so a review whose head moved on is still listed as it was read until it is updated. The bundled GitHub provider reads the pinned `compare/{base}...{head}` (`per_page=100`, pages 1 to 3, the first page says `total_commits`) and lists at most 250 commits, which is also where GitHub's own list of a pull request's commits stops; messages are shortened at 4000 characters and 200 000 in all, with a note. It lists commits; opening one commit's own changes is not part of this operation.

**`proofread.forge-submitted/1`** (after a submission the host sent): `submitted: {id, url?}`, naming the review that was created.

Every answer is read by `proofread-forge-protocol`, which picks the family by `schema` (`answer.rs`) and reads the review set, fetch and failure above in its `reviews.rs`, `fetch.rs` and `failure.rs`. The field-by-field shapes of the discussion, write, created-comment and revisions answers are specified in the doc comments of the `threads.rs`, `write.rs`, `comment.rs` and `revisions.rs` modules of that crate, and the submission's reading of a write in `review.rs` and of the created review in `submitted.rs`, in the same crate; the bundled `plugins/github` implements every one.

## What the host refuses, and what the reviewer sees

| Refused | What is shown |
| --- | --- |
| An answer of another schema, version, provider or generation, an unknown field, an out-of-bound value, a path that leaves the API origin, a write that does not carry the reviewer's words or the selected findings | The review area says the provider's answer was refused and why; nothing was sent |
| `forge-failure/1` | The failure in words (account required, rejected, not found, unavailable, or the provider's message); for the waiting list, the section says it in its own words with a way to connect the account or to try again |
| A write the reviewer did not confirm | Never sent |
| An answer for an older request | Dropped silently |

## Unsupported operations

A provider declares what it supports, and the workspace says so in words, naming the provider, never as an empty list, a spinner or a failure:

| Operation not declared | Where the reviewer sees it |
| --- | --- |
| `list` | The sidebar's "Waiting for your review" says "<provider> does not list the pull requests waiting for your review." and nothing else in the sidebar changes; the provider is never asked |
| `threads` | The Threads tab of the list column says "<provider> does not support reading a pull request's discussion, so no threads are shown. The diff is unaffected." |
| `commits` | The Commits view (**Commits** under the list column's **more** menu, or Ctrl-Shift-H) shows the description and then "<provider> does not list a pull request's commits, so none are shown here. The description, files and discussion are unaffected."; the provider is never asked |
| `reply` | `url`, `thread` (the root comment id), `text` (the reviewer's own words) | The reviewer asked to prepare a reply |
| `written` | `url`, `thread` | After the host sent a confirmed reply |
| `revisions` | `url` | Asking where the review is now |
| `commits` | `url`, and `pinned: {base, head}` when the review names its revisions | The reviewer opened the commits of a pull request (read when first wanted, again on retry, and again after an update when they were being read) |
| `submit` | `url`, `base`, `head`, `verdict`, `summary`, `findings: [{id, kind: "comparison" \| "file" \| "line", path?, side?, line?, text}]` | The reviewer asked to prepare a submission; only the findings selected for the forge are carried |
| `submitted` | `url` | After the host sent a confirmed submission |

`responsesJson` is an array of `{id, status, authenticated, utf8, size, link, text}` for the reads the host made on the provider's behalf. `text` is present only for a response the provider asked for as text; file content is referred to by response id and never crosses into the script. The `Link` header of a response is `link`, so a provider can follow pages.

## Answers

Every answer is an object with `schema`, `request` (the generation, echoed) and `provider` (the provider id, echoed). Unknown fields are refused. One of:

**`proofread.forge-fetch/1`** asks the host to read. Extra field `requests`: 1 to 128 objects `{id, path, accept?, body?}`. `id` is a token (at most 64 characters of letters, digits, `-`, `_`, `.`, `:`) not reused in the answer; `path` is origin-relative (a single leading `/`, at most 2048 characters, no whitespace, controls, `\`, `#`, `@`, or `..` segment); `accept` is an optional plain media type; `body` is `"text"` (default) or `"content"`. Only reads are expressible. The host resolves each path against the API address, attaches the connected account's credential if there is one, performs the reads (at most 6 rounds per request, 2 MiB per response) and calls `provide` again with the responses.

**`proofread.forge-failure/1`** says why the provider cannot supply the answer. Extra fields `kind` (`account-required`, `account-rejected`, `not-found`, `unavailable`, `too-large` or `failed`) and `message` (at most 600 characters). The workspace states it in its own words; the account kinds lead to the account dialog. `too-large` says a review has more files than a review can carry or than the forge lists, so it cannot be opened in full: the message should say what the limit is and how many files the review has, and the workspace shows it as its own state (not a generic failure) with a way to open another.

**`proofread.forge-reviews/2`** (for `list` and `open`) carries `reviews`, at most 16:

```text
{ id, title, context, description?, revisions?, comparisons: [ comparison ] }
comparison = { id, original: { id, label }, modified: { id, label }, files: [ file ],
               later?: { original, modified, accept? }, files_note?: string }                // at most 8 comparisons, 300 files
file       = { path, original_path?, original_mode?, modified_mode?,
               original: side | null, modified: side | null }                                // at least one side
           | [ path, original_path | null, original: later | null, modified: later | null ]   // a compact row
later      = [ mode | null, identity ]                                                       // a side read when its file opens
side       = { response: "<id of a content response>" }                                   // read by the host
           | { media, schema, encoding: "base64", bytes: "<canonical padded base64>" }    // inline content
revisions  = [ { role, name, id } ]                                                        // at most 6
```

`original_mode` and `modified_mode` are optional: the file's mode on that side as one to eight octal digits (`"100644"`, `"100755"`), allowed only for a side the file has. They are the same facts a local review gets from Git. A file whose two sides carry different modes over equal content is shown as a mode-only change ("Mode changed 100644 → 100755 (now executable), content unchanged"), and a coverage mark does not carry across a mode change. A provider that omits them (every provider written before they existed) leaves modes *not known*: the host invents no mode change, the review header says "File modes are not known for this review, so a mode-only change cannot be identified", a file with no changed lines is captioned "No lines changed · file modes not known", and marks carry on paths and contents only (the update summary says so). Modes count as known for a comparison only when every side of every file declares one; a provider that could read only some should declare none.

**Compact rows and sides read later.** The script runtime returns at most 4096 values and 1024 object keys in one answer, so a review of hundreds of files cannot spend an object and several keys on each file, and cannot have a read for every side before it opens. A comparison may therefore list a file as a row, `[path, original_path, original, modified]`, whose sides are `null` (the file has no such side) or `[mode, identity]`: the side's mode (`null` when unknown) and `identity`, the forge's own name for that exact content (at most 128 identity characters), which is required because nothing of the content is loaded. A row's sides are *read later*: the comparison carries `later: {original, modified, accept?}`, one path template for each side in which `{path}` (exactly once) stands for the side's path, percent-encoded segment by segment (the original side's path is `original_path` when the file has one). Each template, once filled in, is an origin-relative fetch path with the rules of the fetch above. Nothing is read when the review opens: the host reads the two sides of a file, with the account's credential, only when the reviewer opens that file, and the review then holds its content like any other. A file that cannot be read stays listed, says why and is not asked for again. A review that lists some files as rows and some as objects is allowed; a provider reads a small review in full (objects, with `response` sides) and lists a large one as rows. Identities make coverage and mode-only detection (`equal identities, different modes`) work without the content; equal identities are the same content.

`files_note` is an optional note (one line, at most 300 characters) in the provider's own words on how complete the comparison's file list is: a forge that lists at most so many files says its list may have been cut off. The workspace shows it beside the files (in the review's header), as a status, never as the refusal of a review that is too large to open.

The bundled GitHub provider reads GitHub's comparison once, `compare/{base}...{head}?per_page=100`. GitHub documents that `per_page` and `page` page a comparison's *commits*, that its changed files are only on the first page and number at most 300 for the whole comparison, and that there is no flag when it cut them; so the provider takes every file from that first page and follows no later page for files. It finds truncation from the pull request's own `changed_files` (a count for the pull request's current head against its base): when the revisions read are the pull request's current ones and the count is larger than the files received, the review fails with `too-large`, naming both numbers; when exactly 300 files arrive and the true count cannot be known (the read head is no longer the current one), the review opens with a `files_note` saying the list may be cut off at 300. A pull request of up to 40 files is read in full; a larger one is listed as rows and read file by file. A pull request over 300 files fails with `too-large`, naming the limit and its file count. File modes come from Git trees: `git/trees/{sha}:{directory}` per directory (a form the documentation does not describe), and when that answers 404 or 422 the documented `git/trees/{sha}?recursive=1`, before the modes are declared unknown.

Bounds: ids (review, comparison, snapshot) at most 160 characters after the host namespaces them, titles 120, context 200, snapshot labels 120, description 8000, paths 200, revision role 24, name 120, id 64, at most 512 KiB of content in all. A side over 256 KiB is described as not loaded with its real size. `media: "text/plain"` with `schema: "text/plain"` is text; any other pair is an opaque artifact that a comparison tool may be offered. Revision roles `Base` and `Head` are what findings, the handoff and submission name; `Merge base` is optional. A forge review is read at exactly the revisions the answer pins.

**`proofread.forge-threads/1`** (for `threads`): `threads: [{root, location, comments}]`, `conversation: [{kind, state?, id, author, created_at, body, url?}]` and `truncated: {threads, conversation, summaries}`. `location` is `{kind: "file", path}` or `{kind: "line", path, current, original}` where an anchor is `{side: "original" | "modified", line, revision}` and `current` is `null` when the forge no longer places the thread on a line. A comment is `{id, author, created_at, body, url?}` (body at most 8000 characters). Text is shown exactly as written, never interpreted.

**`proofread.forge-waiting/1`** (for `list` with a `repository`): `waiting`, at most 50 rows, each `[url, number, title, author]`: the pull request's web address (an `http` or `https` address of at most 300 characters, no whitespace and no user name or password, unique in the list: it is what the reviewer opens), its number (a whole number from 1), its title (one printable line of 1 to 200 characters) and its author's login (1 to 100 printable characters). A row, not an object, because the script runtime returns at most 4096 values and 1024 object keys in one answer. An empty list is the real answer "none waiting". The host makes the provider's reads with the connected account's credential; a provider that finds the reads unauthenticated answers `forge-failure/1` with `account-required`, which the sidebar shows as "no account connected" with a way to connect one. The bundled GitHub provider declares `source: false` and reads one search, `search/issues?q=is:pr is:open review-requested:@me repo:{owner}/{name}&per_page=50` (GitHub's most recently updated first), and lists what it returns; a repository address that does not name `owner/name` on a GitHub host is answered with `failed`.

**`proofread.forge-write/1`** (for `reply` and `submit`) describes exactly one write: `write: {method: "POST", path, body, accept?, destination, account?}`. `path` is origin-relative with no query; `body` is a JSON object (at most 20 000 characters for a reply, 512 KiB for a submission); `destination` says where it goes (at most 300 characters). For a reply, the reviewer's `text` must appear unchanged in `body`. For a submission, `body` is the review request `{commit_id, event: "COMMENT" | "APPROVE" | "REQUEST_CHANGES", body?, comments?: [{path, line, side: "LEFT" | "RIGHT", body}]}`. The host refuses it unless the commit is the pinned head, the event is the chosen verdict, every selected line finding is exactly one comment at its path, line and side with its words unchanged and no other comment exists, and the review body carries the summary and every comparison and file finding unchanged.

**`proofread.forge-comment/1`** (after a reply the host sent): `comment`, the created comment, shaped like a thread comment.

**`proofread.forge-revisions/1`** (for `revisions`): `base: {name, id}` and `head: {name, id}`, where the review is now. It changes nothing on screen.

**`proofread.forge-commits/1`** (for `commits`): `commits`, `truncated` and optionally `total`. `commits` is at most 300 rows, **oldest to newest**, each row `[id, parents, subject, message, author, authored_at, url]`: the commit's full id (an identity, at most 64 characters, unique in the list); `parents`, at most 8 full ids; `subject`, one printable line of 1 to 300 characters (the first line of the message); `message`, the whole message as written (at most 8000 characters, 400 000 in all; text shown exactly as written, never interpreted); `author`, a name of 1 to 100 printable characters; `authored_at`, the forge's own time text (1 to 40 printable characters, shown as given); `url`, a web link with no whitespace (at most 300 characters) or `null`. A row, not an object, because the script runtime returns at most 4096 values and 1024 object keys in one answer. `truncated` says the provider cut its list off at a bound of its own (the list is then a prefix of the oldest commits), and `total`, when the provider knows it, is how many commits the review has in all (a whole number of at least the rows given). The commits are those of the revisions in `pinned`, so a review whose head moved on is still listed as it was read until it is updated. The bundled GitHub provider reads the pinned `compare/{base}...{head}` (`per_page=100`, pages 1 to 3, the first page says `total_commits`) and lists at most 250 commits, which is also where GitHub's own list of a pull request's commits stops; messages are shortened at 4000 characters and 200 000 in all, with a note. It lists commits; opening one commit's own changes is not part of this operation.

**`proofread.forge-submitted/1`** (after a submission the host sent): `submitted: {id, url?}`, naming the review that was created.

Every answer is read by `proofread-forge-protocol`, which picks the family by `schema` (`answer.rs`) and reads the review set, fetch and failure above in its `reviews.rs`, `fetch.rs` and `failure.rs`. The field-by-field shapes of the discussion, write, created-comment and revisions answers are specified in the doc comments of the `threads.rs`, `write.rs`, `comment.rs` and `revisions.rs` modules of that crate, and the submission's reading of a write in `review.rs` and of the created review in `submitted.rs`, in the same crate; the bundled `plugins/github` implements every one.

## What the host refuses, and what the reviewer sees

| Refused | What is shown |
| --- | --- |
| An answer of another schema, version, provider or generation, an unknown field, an out-of-bound value, a path that leaves the API origin, a write that does not carry the reviewer's words or the selected findings | The review area says the provider's answer was refused and why; nothing was sent |
| `forge-failure/1` | The failure in words (account required, rejected, not found, unavailable, or the provider's message); for the waiting list, the section says it in its own words with a way to connect the account or to try again |
| A write the reviewer did not confirm | Never sent |
| An answer for an older request | Dropped silently |

## Unsupported operations

A provider declares what it supports, and the workspace says so in words, naming the provider, never as an empty list, a spinner or a failure:

| Operation not declared | Where the reviewer sees it |
| --- | --- |
| `list` | The sidebar's "Waiting for your review" says "<provider> does not list the pull requests waiting for your review." and nothing else in the sidebar changes; the provider is never asked |
| `threads` | The discussion button reads "Discussion · not supported", and the notice says "<provider> does not support reading a pull request's discussion, so no threads are shown. The diff is unaffected." |
| `commits` | The disclosure of Ctrl-Shift-H shows the description and then "<provider> does not list a pull request's commits, so none are shown here. The description, files and discussion are unaffected."; the provider is never asked |
| `reply` | Each thread says "<provider> does not support replies from Proofread: there is no way to reply in this thread from here."; the reply command says the same |
| `revisions` | The palette's **Check for a newer revision** is unavailable ("<provider> cannot say whether this pull request moved, so Proofread cannot check for a newer revision.") and a line in the header says "<provider> cannot say whether this pull request moved, so Proofread does not check for a newer revision." |
| `submit` | The draft's Submit command says "<provider> does not take reviews from Proofread, so there is no way to submit this one from here." (a provider that submits but cannot say `revisions` is told so, because the head cannot be rechecked) |
| a verdict | The verdict is shown disabled, "not offered by this provider", with a line naming the provider and the verdicts it does not take |

Reading, private findings, coverage and the handoff are unaffected. The host never calls the plugin for an operation it did not declare.

## Generation and staleness

A request belongs to one provider and one generation. An answer is accepted only if it echoes both. Opening another review, or unloading the plugin, drops what the previous request produced, so a late answer cannot land in another review. The waiting list belongs to the open repository, not to a review: opening a review does not end it, and a new read, or another repository, makes an answer to the earlier read stale. An update is an `open` at newer revisions whose answer is staged and applied in one step.

## What the host owns

The account and its token (the provider never sees it; reads carry it, written by the host only, and only to the origin the account was connected for, over `https` or to this computer's loopback host), the network, selecting findings, the preview, the confirmation and the single send of a reply or a submission, recording what was sent, rechecking the head before sending, and pausing on a change.

Redirects: the host follows up to three redirects of a read within the address's own origin (scheme, host and port) and none of a write. A read redirected to another origin is not followed: the provider receives the redirect answer itself, status and all, and no other host ever sees the token.

## Examples

- `fixtures/forge-example-plugin`: the smallest provider; declares only `open` and answers with data of its own. Start here.
- `plugins/github`: all operations against GitHub's API, using fetches.
- `fixtures/forge-spy-plugin` is not an example: it is a probe that checks the token boundary.
