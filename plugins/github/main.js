// Contract: docs/plugins/forge-providers.md. Run it: docs/plugins/README.md, "Run an example".
//
// Proofread's bundled GitHub provider.
//
// This is an ordinary forge plugin: it uses the same provider contract any
// other forge plugin would, declared through `register_forge_provider` and
// answered through the native `ForgeReviews` element. Nothing here is known to
// the host by name.
//
// It has no network capability and never sees an account token. When it needs
// GitHub's data it answers with a *fetch*: a list of read-only requests by path.
// Proofread resolves each path against the API address, attaches the connected
// account's credential if there is one, performs the requests, and calls this
// function again with the responses. File content is referred to by response id
// and read by the host, so it never crosses the script runtime.
//
// Opening a pull request takes up to six rounds:
//   1. the pull request itself (title, description, base and head revisions);
//   2. the comparison of those two revisions (the merge base and changed files):
//      `compare/{base}...{head}?per_page=100`. GitHub pages a comparison's
//      *commits* with `per_page` and `page`, and lists the changed files only on
//      the first page, up to 300 for the whole comparison, with no flag when
//      there were more. This provider therefore reads the first page alone for
//      its files, however many commits there are. Truncation is found without
//      a flag: the pull request's own `changed_files` (a count for its current
//      head against its base) is compared with the files received. When the
//      read revisions are the pull request's current ones and the count is
//      larger, the review is refused as "too large", naming both numbers; when
//      exactly 300 files arrive and the true count cannot be known (the read
//      head is no longer the current one), the review opens and says the list
//      may be cut off at 300 (`files_note`), which is not the refusal;
//   3. the file modes of the changed files on each side (GitHub's comparison
//      names none): the Git trees of the merge base and of the head, one read
//      per directory a changed file lives in (`git/trees/{sha}:{dir}`, a form
//      GitHub's documentation does not describe), or one recursive read per side
//      when there are many directories. A side whose per-directory reads answer
//      404 or 422 is read again with the documented recursive request
//      (`git/trees/{sha}?recursive=1`). A tree that still cannot be read (404,
//      too large, `truncated`) leaves the modes unknown; the review still
//      opens and the workspace says modes are not known for it;
//   4. the content of each changed file on each side, but only for a pull
//      request of up to EAGER_FILES files. A larger one lists every file as a
//      compact row whose sides are *read later* (see `row` and the comparison's
//      `later` templates): the host reads a file's two sides only when the
//      reviewer opens that file, so opening a pull request of 250 files does
//      not take 500 reads, and the answer fits the script runtime's allowance
//      of 4096 values and 1024 object keys. A side read later carries the
//      identity GitHub gives its content (the blob id), so coverage and
//      mode-only detection do not depend on the content having been read.
//
// A request may name `pinned` revisions: the base and head a reviewer already
// read. Rounds 2 and 3 then use those revisions, not the ones the pull request
// has now, so a pull request that moved on is shown as it was read. Round 1 is
// still made for the title, the description and the current revisions, which
// the review states as "Current base" and "Current head" beside the pinned ones.
//
// Looking for a newer revision (`revisions`) is one read: the pull request
// itself. It answers with the base and head the pull request has now, and
// nothing else, so a review that fell behind can say so without being re-read.
// Updating is an ordinary `open` at the newer revisions.
//
// Listing the commits (`commits`) reads the comparison of the *pinned*
// revisions, `compare/{base}...{head}`, a page of 100 commits at a time up to
// MAX_COMMITS (GitHub's own list of a pull request's commits stops at 250), so
// it describes the revisions the review was read at, not the pull request's
// current head, and says in its answer when the bound cut the list off.
//
// Reading the discussion (`threads`) is also only reads. It asks for the pull
// request's review comments, its conversation and its review summaries, a page
// at a time by following `Link: rel="next"` up to MAX_PAGES pages of 100, and
// says in its answer when that bound cut a list off.
//
// Replying (`reply`) is the one operation here that writes, and it cannot send:
// it only *prepares* a request. It asks the host for the connected account's
// login (a read), then answers with the one POST that would post the reply. The
// host shows that to the reviewer and sends it only after they confirm. When
// the host did send it, it calls this provider again (`written`) with what
// GitHub answered, and this provider says which comment was created.
//
// Submitting a review (`submit`) is the other write, and it cannot send either.
// The host gives this provider only the findings the reviewer selected, a
// summary, a verdict and the revisions the review is pinned to. The provider
// reads the diff GitHub has for those revisions (a GET), checks that every
// comment is on a line GitHub's diff contains, and answers with the one
// `POST .../pulls/N/reviews` that would create the review. The host reads that
// request back against what the reviewer selected, shows it, rechecks the pull
// request's head and sends it only after the reviewer confirms.
//
// Listing (`list`, asked for a repository) is one read: the open pull requests
// whose review is requested from the connected account, so the sidebar can say
// what is waiting. The host sends only the repository's address, with any
// credential in a remote already removed.
//
// Operations this provider does not declare are not offered by the host.
import { View, div } from "gpui-kit";
import { ForgeReviews } from "proofread-native";
import { declare_headless, register_forge_provider } from "proofread";

const PROVIDER = "github";
const PROVIDER_TITLE = "GitHub";
const API = "https://api.github.com";
const HOSTS = ["github.com", "www.github.com"];

const RESULT_SCHEMA = "proofread.forge-reviews/2";
const THREADS_SCHEMA = "proofread.forge-threads/1";
const WRITE_SCHEMA = "proofread.forge-write/1";
const COMMENT_SCHEMA = "proofread.forge-comment/1";
const SUBMITTED_SCHEMA = "proofread.forge-submitted/1";
const REVISIONS_SCHEMA = "proofread.forge-revisions/1";
const COMMITS_SCHEMA = "proofread.forge-commits/1";
const FETCH_SCHEMA = "proofread.forge-fetch/1";
const FAILURE_SCHEMA = "proofread.forge-failure/1";

const JSON_ACCEPT = "application/vnd.github+json";
const RAW_ACCEPT = "application/vnd.github.raw+json";

// The contract's own bounds; text over them is shortened here, with a note,
// rather than refused by the host.
const MAX_TITLE = 120;
const MAX_DESCRIPTION = 7800;
const MAX_CONTEXT = 200;
// GitHub's comparison lists at most 300 files, and the host accepts at most 300
// in one comparison: the smaller of the two is the limit of a review.
const MAX_FILES = 300;
// Listing commits: GitHub's compare pages 100 commits at a time; at most this
// many are read (its list of a pull request's commits stops at 250 too), each
// with a message of at most MAX_COMMIT_MESSAGE characters and at most
// MAX_COMMIT_MESSAGES characters of messages in all.
const COMMIT_PAGE = 100;
const MAX_COMMITS = 250;
const MAX_COMMIT_MESSAGE = 4000;
const MAX_COMMIT_MESSAGES = 200000;
// A pull request of up to this many files is read in full when it opens (two
// reads per file, at most 128 reads in one round); a larger one reads each
// file when it is opened.
const EAGER_FILES = 40;
// Reading file modes: up to this many directories per side are read one tree
// each (non-recursive); a pull request that touches more reads one recursive
// tree per side instead.
const MAX_TREE_DIRS = 24;
// Reading a discussion: how many pages of 100 are followed per list, how many
// characters one comment keeps, and how many characters of comments are kept in
// all (the host's runtime passes a bounded amount of text back).
const MAX_PAGES = 5;
const MAX_BODY = 7800;
const MAX_BODY_TOTAL = 300000;

const REPOSITORY_URL = /^https?:\/\/(?:www\.)?github\.com\/([^/\s?#]+)\/([^/\s?#]+)\/?$/i;
const WAITING_SCHEMA = "proofread.forge-waiting/1";
// The contract's bound on a waiting list.
const MAX_WAITING = 50;
const BRANCH_PULL_SCHEMA = "proofread.forge-branch-pull/1";
// The open pull requests read to find a branch's: GitHub lists the newest
// first, and only the ones whose head is that branch are kept.
const MAX_BRANCH_PULLS = 30;

const PULL_URL = /^https?:\/\/(?:www\.)?github\.com\/([^/\s]+)\/([^/\s]+)\/pull\/(\d+)(?:[/?#].*)?$/i;

function printable(text) {
  return String(text ?? "").replace(/[\u0000-\u001f\u007f]/g, " ").trim();
}

function shorten(text, limit) {
  const chars = Array.from(printable(text));
  return chars.length <= limit ? chars.join("") : `${chars.slice(0, limit - 1).join("")}…`;
}

function description(body) {
  const text = String(body ?? "").replace(/\r\n/g, "\n").replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, " ");
  const chars = Array.from(text);
  if (chars.length <= MAX_DESCRIPTION) return text.trimEnd();
  return `${chars.slice(0, MAX_DESCRIPTION).join("").trimEnd()}\n\n[Description shortened to fit.]`;
}

function encodePath(path) {
  return path.split("/").map(encodeURIComponent).join("/");
}

// A short stable name for a path, for an identity that has no blob id to use.
function fnv(text) {
  let hash = 0x811c9dc5;
  for (const char of text) {
    hash ^= char.codePointAt(0);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

// One changed file of a large pull request as a compact row (see the contract:
// an object per file would spend the script runtime's allowance of 1024 object
// keys on a few hundred files): [path, original path, original, modified], each
// side null or [mode, identity].
function row(side) {
  const of = (part) => (part ? [part.mode ?? null, part.identity] : null);
  return [
    side.file.filename,
    side.file.status === "renamed" && side.file.previous_filename
      ? side.file.previous_filename
      : null,
    of(side.original),
    of(side.modified),
  ];
}

function parentOf(path) {
  const slash = path.lastIndexOf("/");
  return slash < 0 ? "" : path.slice(0, slash);
}

// The reads that give the modes of `paths` at `sha`: a tree per directory, or
// one recursive tree when the paths are spread over too many directories.
function treeReads(base, sha, side, paths) {
  const directories = [...new Set(paths.map(parentOf))];
  if (directories.length === 0) return [];
  if (directories.length <= MAX_TREE_DIRS) {
    return directories.map((directory, index) => ({
      id: `t${side}${index}`,
      directory,
      path: `${base}/git/trees/${sha}${directory ? `:${encodePath(directory)}` : ""}`,
    }));
  }
  return [{ id: `t${side}r`, directory: null, path: `${base}/git/trees/${sha}?recursive=1` }];
}

// What the reads of one side say: path -> {mode, sha}, or null when any tree could
// not be read whole (so the side's modes are not known).
function readModes(reads, responses) {
  const modes = new Map();
  for (const read of reads) {
    const response = responses.get(read.id);
    if (!response || response.status !== 200 || typeof response.text !== "string") return null;
    let tree;
    try {
      tree = JSON.parse(response.text);
    } catch {
      return null;
    }
    if (tree.truncated || !Array.isArray(tree.tree)) return null;
    for (const entry of tree.tree) {
      if (typeof entry.mode !== "string") continue;
      const prefix = read.directory ? `${read.directory}/` : "";
      modes.set(`${prefix}${entry.path}`, { mode: entry.mode, sha: entry.sha });
    }
  }
  return modes;
}

// One side's modes, or the reads still to make. The `{sha}:{dir}` form is not
// in GitHub's documentation: when a directory read of it answers 404 or 422,
// the side is read again with the documented recursive request, which the
// answer to this call asks for next.
function sideModes(base, sha, side, paths, responses) {
  const reads = treeReads(base, sha, side, paths);
  const missing = reads.filter((read) => !responses.has(read.id));
  if (missing.length > 0) return { need: missing, modes: null };
  const refused = reads.some(
    (read) =>
      read.directory !== null && [404, 422].includes(responses.get(read.id).status),
  );
  if (refused) {
    const recursive = { id: `t${side}r`, directory: null, path: `${base}/git/trees/${sha}?recursive=1` };
    if (!responses.has(recursive.id)) return { need: [recursive], modes: null };
    return { need: [], modes: readModes([recursive], responses) };
  }
  return { need: [], modes: readModes(reads, responses) };
}

function answer(generation, provider, fields) {
  return { request: generation, provider, ...fields };
}

// Turns a response that is not a success into the failure the reviewer sees.
// `authenticated` says whether the host attached an account, which is what
// separates "connect an account" from "that account was refused". GitHub
// answers 404 for a private repository it will not show you, so an anonymous
// 404 cannot honestly be called "not found".
function refusal(generation, provider, response, what) {
  const status = response.status;
  if (status === 200) return null;
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  if (status === 401 || status === 403) {
    return response.authenticated
      ? fail("account-rejected", `GitHub refused the connected account (HTTP ${status}).`)
      : fail("account-required", `GitHub needs an account to show this ${what} (HTTP ${status}).`);
  }
  if (status === 404) {
    return response.authenticated
      ? fail("not-found", `GitHub has no ${what} at this address.`)
      : fail(
          "account-required",
          `GitHub does not show this ${what} without an account. It may not exist, or it may be private.`,
        );
  }
  if (status === 429 || status >= 500) {
    return fail("unavailable", `GitHub answered with an error (HTTP ${status}).`);
  }
  return fail("failed", `GitHub answered unexpectedly (HTTP ${status}).`);
}

function parse(response) {
  if (typeof response.text !== "string") {
    throw new Error("GitHub's answer was too large to read");
  }
  return JSON.parse(response.text);
}

// A pull request is too large for a review it cannot open in full: said as
// its own state, with what the limit is and what the pull request has.
function tooLarge(generation, provider, count, why) {
  const has = `This pull request changes ${count} files`;
  return answer(generation, provider, {
    schema: FAILURE_SCHEMA,
    kind: "too-large",
    message: `${has}. ${why ?? `Proofread opens at most ${MAX_FILES} files in one review, which is also all GitHub's comparison lists`}, so this review cannot be opened in full.`,
  });
}

function comparePath(base, baseSha, headSha, page) {
  return `${base}/compare/${baseSha}...${headSha}?per_page=${COMMIT_PAGE}${page > 1 ? `&page=${page}` : ""}`;
}

// What page `page` of the comparison of two revisions says. Pages are of
// *commits*; the changed files are on the first page only. Returns one of:
//   { need: request }    the page to ask for;
//   { failed: response } a page that was not a success;
//   { unreadable: true } a page too large for the host to hand over;
//   { mergeBase, files, commits, total } the page read, where `files` is empty
//   after the first page.
function readComparison(base, baseSha, headSha, responses, page = 1) {
  const response = responses.get(`compare${page}`);
  if (!response) {
    return { need: { id: `compare${page}`, path: comparePath(base, baseSha, headSha, page), accept: JSON_ACCEPT } };
  }
  if (response.status !== 200) return { failed: response };
  if (typeof response.text !== "string") return { unreadable: true };
  const parsed = JSON.parse(response.text);
  return {
    mergeBase: parsed.merge_base_commit?.sha,
    files: parsed.files ?? [],
    commits: parsed.commits ?? [],
    total: parsed.total_commits,
  };
}

function openPullRequest(generation, provider, url, pinned, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const fetch = (requests) =>
    answer(generation, provider, { schema: FETCH_SCHEMA, requests });

  const match = PULL_URL.exec(url);
  if (!match) {
    return fail(
      "failed",
      "That address is not a GitHub pull request. Use a link like https://github.com/owner/repo/pull/123.",
    );
  }
  const [, owner, repo, number] = match;
  const repository = `${owner}/${repo}`;
  const base = `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`;

  // Round 1: the pull request.
  const pull = responses.get("pull");
  if (!pull) {
    return fetch([{ id: "pull", path: `${base}/pulls/${number}`, accept: JSON_ACCEPT }]);
  }
  const pullRefusal = refusal(generation, provider, pull, "pull request");
  if (pullRefusal) return pullRefusal;
  const pr = parse(pull);
  // What the review is read at: the pinned revisions when the reviewer already
  // read it, else what the pull request is now.
  const baseSha = pinned ? pinned.base : pr.base.sha;
  const headSha = pinned ? pinned.head : pr.head.sha;
  // The pull request's own file count describes its current revisions; it says
  // nothing about the revisions of a pull request that has moved on.
  const moved = Boolean(pinned) && (pinned.base !== pr.base.sha || pinned.head !== pr.head.sha);
  if (!moved && pr.changed_files > MAX_FILES) return tooLarge(generation, provider, pr.changed_files);

  // Round 2: the comparison, which names the merge base and the changed files
  // (all on its first page).
  const compared = readComparison(base, baseSha, headSha, responses);
  if (compared.need) return fetch([compared.need]);
  if (compared.failed) return refusal(generation, provider, compared.failed, "comparison");
  if (compared.unreadable) {
    return answer(generation, provider, {
      schema: FAILURE_SCHEMA,
      kind: "too-large",
      message:
        "GitHub's comparison of this pull request, which carries the text of every change, is larger than Proofread can read in one go, so this review cannot be opened in full.",
    });
  }
  const mergeBase = compared.mergeBase;
  if (!mergeBase) {
    return fail("failed", "GitHub's comparison did not name a merge base.");
  }
  const changed = compared.files;
  // GitHub lists at most 300 files and says nothing when it cut the list. The
  // pull request's own count is the only witness, and only for its current
  // revisions: a list shorter than that count is not the pull request.
  if (!moved && typeof pr.changed_files === "number" && changed.length < pr.changed_files) {
    return tooLarge(
      generation,
      provider,
      pr.changed_files,
      `GitHub's comparison listed ${changed.length} of them and no more`,
    );
  }
  const mayBeCut = changed.length >= MAX_FILES && !(!moved && pr.changed_files === changed.length);

  // Round 3: the modes of the changed files at the merge base and at the head.
  const originalPaths = [];
  const modifiedPaths = [];
  for (const file of changed) {
    if (file.status !== "added" && file.status !== "copied") {
      originalPaths.push(file.previous_filename ?? file.filename);
    }
    if (file.status !== "removed") modifiedPaths.push(file.filename);
  }
  const original = sideModes(base, mergeBase, "o", originalPaths, responses);
  const modified = sideModes(base, headSha, "h", modifiedPaths, responses);
  const treeWanted = [...original.need, ...modified.need];
  if (treeWanted.length > 0) {
    return fetch(treeWanted.map((read) => ({ id: read.id, path: read.path, accept: JSON_ACCEPT })));
  }
  const originalModes = original.modes;
  const modifiedModes = modified.modes;
  // A side is known only when both of its trees were read; with either
  // unknown no mode is declared at all, so no change is invented from half of
  // the truth.
  const modesKnown = originalModes !== null && modifiedModes !== null;

  // Round 4: each changed file's content at the merge base and at the head.
  const lazy = changed.length > EAGER_FILES;
  const sides = changed.map((file, index) => {
    const status = file.status;
    const hasOriginal = status !== "added" && status !== "copied";
    const hasModified = status !== "removed";
    const originalPath = file.previous_filename ?? file.filename;
    return {
      file,
      original: hasOriginal
        ? {
            id: `o${index}`,
            path: `${base}/contents/${encodePath(originalPath)}?ref=${mergeBase}`,
            mode: modesKnown ? originalModes.get(originalPath)?.mode : undefined,
            // GitHub's id for that content; without trees, the merge base and
            // the path name it (it changes only if the merge base does).
            identity: (modesKnown && originalModes.get(originalPath)?.sha) ||
              `rev-${mergeBase.slice(0, 12)}-${fnv(originalPath)}`,
          }
        : null,
      modified: hasModified
        ? {
            id: `m${index}`,
            path: `${base}/contents/${encodePath(file.filename)}?ref=${headSha}`,
            mode: modesKnown ? modifiedModes.get(file.filename)?.mode : undefined,
            identity: file.sha || (modesKnown && modifiedModes.get(file.filename)?.sha) ||
              `rev-${headSha.slice(0, 12)}-${fnv(file.filename)}`,
          }
        : null,
    };
  });
  const wanted = lazy
    ? []
    : sides.flatMap((side) => [side.original, side.modified]).filter((side) => side !== null);
  if (wanted.some((side) => !responses.has(side.id))) {
    return fetch(
      wanted.map((side) => ({ id: side.id, path: side.path, accept: RAW_ACCEPT, body: "content" })),
    );
  }
  for (const side of wanted) {
    const content = responses.get(side.id);
    const failed = refusal(generation, provider, content, "file");
    if (failed) return failed;
  }

  const baseName = printable(pr.base.ref);
  const headName = printable(pr.head.ref);
  const id = `${repository}#${number}`;
  const state = pr.merged_at ? "merged" : pr.state;
  return answer(generation, provider, {
    schema: RESULT_SCHEMA,
    reviews: [
      {
        id,
        title: shorten(pr.title, MAX_TITLE) || `Pull request ${number}`,
        context: shorten(`${id} · ${state} · ${baseName} ← ${headName}`, MAX_CONTEXT),
        description: description(pr.body),
        revisions: [
          { role: "Base", name: shorten(baseName, 100), id: baseSha },
          { role: "Head", name: shorten(headName, 100), id: headSha },
          { role: "Merge base", name: shorten(baseName, 100), id: mergeBase },
          // What the pull request is now, beside what is being read: a later
          // update can tell the reviewer the two differ.
          ...(pinned
            ? [
                { role: "Current base", name: shorten(baseName, 100), id: pr.base.sha },
                { role: "Current head", name: shorten(headName, 100), id: pr.head.sha },
              ]
            : []),
        ],
        comparisons: [
          {
            // The comparison is identified by the revisions it compares, so a
            // pull request read at newer revisions is another comparison of the
            // same review.
            id: `${id}@${baseSha.slice(0, 12)}..${headSha.slice(0, 12)}`,
            original: { id: mergeBase, label: `${shorten(baseName, 80)}@${mergeBase.slice(0, 7)}` },
            modified: { id: headSha, label: `${shorten(headName, 80)}@${headSha.slice(0, 7)}` },
            ...(mayBeCut
              ? {
                  files_note: `This file list may be cut off: GitHub lists at most ${MAX_FILES} changed files for a comparison, and this one lists exactly ${MAX_FILES}.`,
                }
              : {}),
            // A pull request too large to read in full lists every file as a
            // row and says where a side is read from when its file is opened.
            ...(lazy
              ? {
                  later: {
                    original: `${base}/contents/{path}?ref=${mergeBase}`,
                    modified: `${base}/contents/{path}?ref=${headSha}`,
                    accept: RAW_ACCEPT,
                  },
                }
              : {}),
            files: lazy ? sides.map(row) : sides.map((side) => ({
              path: side.file.filename,
              // A renamed file names the path it had, so the reader shows a
              // rename instead of a modification at the new path.
              ...(side.file.status === "renamed" && side.file.previous_filename
                ? { original_path: side.file.previous_filename }
                : {}),
              ...(side.original?.mode ? { original_mode: side.original.mode } : {}),
              ...(side.modified?.mode ? { modified_mode: side.modified.mode } : {}),
              original: side.original ? { response: side.original.id } : null,
              modified: side.modified ? { response: side.modified.id } : null,
            })),
          },
        ],
      },
    ],
  });
}

// The address of the next page of a list, as a path on the API, or null.
function nextPath(response) {
  if (!response.link) return null;
  for (const part of response.link.split(",")) {
    const match = /<([^>]+)>\s*;\s*rel="next"/.exec(part);
    if (match) {
      const path = /^https?:\/\/[^/]+(\/.*)$/.exec(match[1]);
      return path ? path[1] : null;
    }
  }
  return null;
}

// What one list of the discussion gave, following its pages round by round.
// `wanted` says what is still to ask for; `items` is what arrived.
function readList(name, firstPath, responses) {
  const items = [];
  let wanted = null;
  let truncated = false;
  let failed = null;
  for (let page = 1; page <= MAX_PAGES; page += 1) {
    const response = responses.get(`${name}${page}`);
    const path = page === 1 ? firstPath : nextPath(responses.get(`${name}${page - 1}`) ?? {});
    if (!response) {
      if (path) wanted = { id: `${name}${page}`, path, accept: JSON_ACCEPT };
      return { items, wanted, truncated, failed };
    }
    if (response.status !== 200) return { items, wanted, truncated, failed: response };
    items.push(...parse(response));
    const following = nextPath(response);
    if (!following) return { items, wanted, truncated, failed };
    if (page === MAX_PAGES) truncated = true;
  }
  return { items, wanted, truncated, failed };
}

function commentBody(text, budget) {
  const clean = String(text ?? "")
    .replace(/\r\n/g, "\n")
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, " ");
  const chars = Array.from(clean);
  const body =
    chars.length <= MAX_BODY
      ? clean
      : `${chars.slice(0, MAX_BODY).join("")}\n[Comment shortened to fit.]`;
  budget.left -= body.length;
  return body;
}

function commentOf(raw, budget, at) {
  return {
    id: String(raw.id),
    author: shorten(raw.user?.login, 100) || "unknown",
    created_at: shorten(at ?? raw.created_at, 40) || "unknown",
    body: commentBody(raw.body, budget),
    ...(raw.html_url ? { url: shorten(raw.html_url, 300).replace(/\s/g, "") } : {}),
  };
}

function lineAnchor(side, line, revision) {
  return line && revision ? { side, line, revision: String(revision) } : null;
}

function threadLocation(raw) {
  if (raw.subject_type === "file" || (raw.line == null && raw.original_line == null)) {
    return { kind: "file", path: shorten(raw.path, 200) };
  }
  const side = raw.side === "LEFT" ? "original" : "modified";
  const original = lineAnchor(side, raw.original_line ?? raw.line, raw.original_commit_id ?? raw.commit_id);
  if (!original) return { kind: "file", path: shorten(raw.path, 200) };
  return {
    kind: "line",
    path: shorten(raw.path, 200),
    current: lineAnchor(side, raw.line, raw.commit_id),
    original,
  };
}

function readThreads(generation, provider, url, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const match = PULL_URL.exec(url);
  if (!match) return fail("failed", "That address is not a GitHub pull request.");
  const [, owner, repo, number] = match;
  const base = `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`;
  const lists = {
    rc: `${base}/pulls/${number}/comments?per_page=100`,
    ic: `${base}/issues/${number}/comments?per_page=100`,
    rv: `${base}/pulls/${number}/reviews?per_page=100`,
  };
  const read = Object.fromEntries(
    Object.entries(lists).map(([name, path]) => [name, readList(name, path, responses)]),
  );
  for (const list of Object.values(read)) {
    if (list.failed) {
      return refusal(generation, provider, list.failed, "discussion") ??
        fail("failed", "GitHub's answer could not be read.");
    }
  }
  const wanted = Object.values(read)
    .map((list) => list.wanted)
    .filter((request) => request !== null);
  if (wanted.length > 0 || responses.size === 0) {
    return answer(generation, provider, {
      schema: FETCH_SCHEMA,
      requests: responses.size === 0
        ? Object.entries(lists).map(([name, path]) => ({ id: `${name}1`, path, accept: JSON_ACCEPT }))
        : wanted,
    });
  }

  const budget = { left: MAX_BODY_TOTAL };
  let cut = { threads: read.rc.truncated, conversation: read.ic.truncated, summaries: read.rv.truncated };
  const roots = new Map();
  const order = [];
  const replies = [];
  for (const raw of read.rc.items) {
    if (budget.left < 0) {
      cut.threads = true;
      break;
    }
    if (raw.in_reply_to_id == null) {
      roots.set(raw.id, { raw, comments: [commentOf(raw, budget)] });
      order.push(raw.id);
    } else {
      replies.push(raw);
    }
  }
  for (const raw of replies) {
    // A reply names the first comment of its thread; follow a reply to a reply
    // up to it.
    let parent = raw.in_reply_to_id;
    const seen = new Set();
    while (!roots.has(parent) && !seen.has(parent)) {
      seen.add(parent);
      const next = read.rc.items.find((item) => item.id === parent);
      if (!next || next.in_reply_to_id == null) break;
      parent = next.in_reply_to_id;
    }
    const thread = roots.get(parent);
    if (!thread) {
      // Its first comment was not read: say so rather than hide the reply.
      cut.threads = true;
      continue;
    }
    if (budget.left < 0) {
      cut.threads = true;
      break;
    }
    thread.comments.push(commentOf(raw, budget));
  }
  const threads = order.map((id) => {
    const thread = roots.get(id);
    return {
      root: String(id),
      location: threadLocation(thread.raw),
      comments: thread.comments.slice(0, 200),
    };
  });
  const conversation = [];
  for (const raw of read.ic.items) {
    if (budget.left < 0) {
      cut.conversation = true;
      break;
    }
    conversation.push({ kind: "comment", ...commentOf(raw, budget) });
  }
  for (const raw of read.rv.items) {
    if (String(raw.body ?? "").trim() === "") continue;
    if (budget.left < 0) {
      cut.summaries = true;
      break;
    }
    conversation.push({
      kind: "summary",
      state: shorten(raw.state, 40) || "COMMENTED",
      ...commentOf(raw, budget, raw.submitted_at),
    });
  }
  conversation.sort((a, b) => (a.created_at < b.created_at ? -1 : a.created_at > b.created_at ? 1 : 0));
  return answer(generation, provider, {
    schema: THREADS_SCHEMA,
    threads,
    conversation,
    truncated: cut,
  });
}

// What a commit's message is shown as: whole, at most MAX_COMMIT_MESSAGE
// characters and, with the other messages, at most MAX_COMMIT_MESSAGES.
function commitMessage(text, budget) {
  const clean = String(text ?? "")
    .replace(/\r\n/g, "\n")
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, " ");
  const chars = Array.from(clean);
  const room = Math.max(0, Math.min(MAX_COMMIT_MESSAGE, budget.left));
  const body = chars.length <= room ? clean : `${chars.slice(0, room).join("")}\n[Message shortened to fit.]`;
  budget.left -= Array.from(body).length;
  return body;
}

// One commit as a compact row (an object per commit would spend the script
// runtime's allowance of 1024 object keys on a few hundred commits):
// [id, parents, subject, message, author, authored_at, url | null].
function commitRow(raw, budget) {
  const message = commitMessage(raw.commit?.message, budget);
  const subject = shorten(message.split("\n")[0], 300) || "(no message)";
  return [
    raw.sha,
    (raw.parents ?? []).slice(0, 8).map((parent) => parent.sha),
    subject,
    message,
    shorten(raw.commit?.author?.name ?? raw.author?.login, 100) || "unknown",
    shorten(raw.commit?.author?.date, 40) || "unknown",
    raw.html_url ? shorten(raw.html_url, 300).replace(/\s/g, "") : null,
  ];
}

// Lists the commits of the *pinned* revisions: the comparison of `base...head`,
// 100 commits a page, oldest first, up to MAX_COMMITS. The first page says how
// many commits there are in all (`total_commits`), so the others are asked for
// together in the next round.
function readCommits(generation, provider, url, pinned, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const match = PULL_URL.exec(url);
  if (!match) return fail("failed", "That is not a GitHub pull request.");
  const [, owner, repo, number] = match;
  const base = `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`;
  let baseSha;
  let headSha;
  if (pinned) {
    baseSha = pinned.base;
    headSha = pinned.head;
  } else {
    // No pinned revisions: the pull request as it is now.
    const pull = responses.get("pull");
    if (!pull) {
      return answer(generation, provider, {
        schema: FETCH_SCHEMA,
        requests: [{ id: "pull", path: `${base}/pulls/${number}`, accept: JSON_ACCEPT }],
      });
    }
    const refused = refusal(generation, provider, pull, "pull request");
    if (refused) return refused;
    const pr = parse(pull);
    baseSha = pr.base.sha;
    headSha = pr.head.sha;
  }
  const first = readComparison(base, baseSha, headSha, responses, 1);
  if (first.need) return answer(generation, provider, { schema: FETCH_SCHEMA, requests: [first.need] });
  if (first.failed) return refusal(generation, provider, first.failed, "comparison");
  if (first.unreadable) {
    return fail(
      "failed",
      "GitHub's comparison of these revisions, which carries the text of every change, is larger than Proofread can read in one go, so its commits cannot be listed.",
    );
  }
  const total = Number.isInteger(first.total) ? first.total : first.commits.length;
  const wanted = Math.min(Math.ceil(Math.min(total, MAX_COMMITS) / COMMIT_PAGE), Math.ceil(MAX_COMMITS / COMMIT_PAGE));
  const pages = [first];
  const missing = [];
  for (let page = 2; page <= wanted; page += 1) {
    const read = readComparison(base, baseSha, headSha, responses, page);
    if (read.need) missing.push(read.need);
    else if (read.failed) return refusal(generation, provider, read.failed, "comparison");
    else if (read.unreadable) return fail("failed", "GitHub's answer could not be read.");
    else pages.push(read);
  }
  if (missing.length > 0) return answer(generation, provider, { schema: FETCH_SCHEMA, requests: missing });
  const budget = { left: MAX_COMMIT_MESSAGES };
  const seen = new Set();
  const rows = [];
  for (const page of pages) {
    for (const raw of page.commits) {
      if (rows.length >= MAX_COMMITS) break;
      if (!raw.sha || seen.has(raw.sha)) continue;
      seen.add(raw.sha);
      rows.push(commitRow(raw, budget));
    }
  }
  return answer(generation, provider, {
    schema: COMMITS_SCHEMA,
    commits: rows,
    truncated: total > rows.length,
    total: Math.max(total, rows.length),
  });
}

// Says where the pull request is now: the revisions it has, from one GET.
function checkRevisions(generation, provider, url, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const match = PULL_URL.exec(url);
  if (!match) return fail("failed", "That is not a GitHub pull request address.");
  const [, owner, repo, number] = match;
  const base = `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`;
  const pull = responses.get("pull");
  if (!pull) {
    return answer(generation, provider, {
      schema: FETCH_SCHEMA,
      requests: [{ id: "pull", path: `${base}/pulls/${number}`, accept: JSON_ACCEPT }],
    });
  }
  const refused = refusal(generation, provider, pull, "pull request");
  if (refused) return refused;
  const pr = parse(pull);
  return answer(generation, provider, {
    schema: REVISIONS_SCHEMA,
    base: { name: shorten(printable(pr.base.ref), 100), id: pr.base.sha },
    head: { name: shorten(printable(pr.head.ref), 100), id: pr.head.sha },
  });
}

// Prepares a reply: the one request that would post it. It sends nothing.
function prepareReply(generation, provider, url, root, text, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const match = PULL_URL.exec(url);
  if (!match || !/^\d+$/.test(String(root))) {
    return fail("failed", "That is not a thread of a GitHub pull request.");
  }
  const [, owner, repo, number] = match;
  const base = `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`;
  const user = responses.get("user");
  if (!user) {
    // Who the reply would be posted as, so the reviewer is shown it.
    return answer(generation, provider, {
      schema: FETCH_SCHEMA,
      requests: [{ id: "user", path: "/user", accept: JSON_ACCEPT }],
    });
  }
  const refused = refusal(generation, provider, user, "account");
  if (refused) return refused;
  const login = shorten(parse(user).login, 100);
  return answer(generation, provider, {
    schema: WRITE_SCHEMA,
    write: {
      method: "POST",
      path: `${base}/pulls/${number}/comments/${root}/replies`,
      body: { body: text },
      accept: JSON_ACCEPT,
      destination: `Reply in thread ${root} of ${owner}/${repo}#${number} on GitHub`,
      account: login || "the connected account",
    },
  });
}

// Says which comment GitHub created from an accepted reply.
function describeWritten(generation, provider, responses) {
  const fail = (message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind: "failed", message });
  const written = responses.get("written");
  if (!written || typeof written.text !== "string") {
    return fail("GitHub's answer to the reply could not be read.");
  }
  return answer(generation, provider, {
    schema: COMMENT_SCHEMA,
    comment: commentOf(parse(written), { left: MAX_BODY_TOTAL }),
  });
}

// The lines of one file's diff that a review comment may be placed on, from the
// `patch` GitHub gives for it: the lines of the original side a hunk shows
// (context and removals) and the lines of the modified side (context and
// additions). GitHub refuses a comment on any other line.
function diffLines(patch) {
  const left = new Set();
  const right = new Set();
  let before = 0;
  let after = 0;
  for (const line of String(patch).split("\n")) {
    const header = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (header) {
      before = Number(header[1]);
      after = Number(header[2]);
      continue;
    }
    if (line.startsWith("\\")) continue; // "\ No newline at end of file"
    if (line.startsWith("+")) {
      right.add(after);
      after += 1;
    } else if (line.startsWith("-")) {
      left.add(before);
      before += 1;
    } else if (line.startsWith(" ")) {
      left.add(before);
      right.add(after);
      before += 1;
      after += 1;
    }
  }
  return { left, right };
}

// Which line comments GitHub's diff cannot take, each with why. A file whose
// diff GitHub did not give (large or binary files come with no `patch`) cannot
// be checked beforehand, so its comments are sent as they are and GitHub's own
// answer is shown if it refuses them; nothing is moved anywhere else.
function linesOutsideTheDiff(findings, compared) {
  const files = new Map(compared.files.map((file) => [file.filename, file]));
  // A comparison that lists exactly 300 files may have been cut off: a file it
  // does not list may still be in the pull request.
  const complete = compared.files.length < MAX_FILES;
  const outside = [];
  for (const found of findings) {
    if (found.kind !== "line") continue;
    const file = files.get(found.path);
    const place = `${found.path} line ${found.line} (${found.side} side, “${shorten(found.text, 40)}”)`;
    if (!file) {
      if (complete) outside.push(`${place}: the pull request does not change this file`);
      continue;
    }
    if (typeof file.patch !== "string") continue;
    const lines = diffLines(file.patch);
    const known = found.side === "original" ? lines.left : lines.right;
    if (!known.has(found.line)) {
      outside.push(`${place}: that line is not in GitHub's diff of this pull request`);
    }
  }
  return outside;
}

// Prepares a review: the one request that would create it. It sends nothing.
function prepareSubmission(generation, provider, url, operation, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const fetch = (requests) =>
    answer(generation, provider, { schema: FETCH_SCHEMA, requests });
  const match = PULL_URL.exec(url);
  if (!match) return fail("failed", "That is not a GitHub pull request.");
  const [, owner, repo, number] = match;
  const base = `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}`;
  const findings = operation.findings ?? [];
  const lines = findings.filter((found) => found.kind === "line");
  const user = responses.get("user");
  if (!user) {
    // Who the review would be posted as, and GitHub's diff of the revisions the
    // review is pinned to, which says what lines a comment can be placed on.
    return answer(generation, provider, {
      schema: FETCH_SCHEMA,
      requests: [
        { id: "user", path: "/user", accept: JSON_ACCEPT },
        ...(lines.length > 0
          ? [
              {
                id: "compare1",
                path: `${base}/compare/${operation.base}...${operation.head}?per_page=100`,
                accept: JSON_ACCEPT,
              },
            ]
          : []),
      ],
    });
  }
  const refused = refusal(generation, provider, user, "account");
  if (refused) return refused;
  const login = shorten(parse(user).login, 100);

  // GitHub's diff of the pinned revisions: all its changed files are on the
  // first page of the comparison.
  const compared = lines.length > 0
    ? readComparison(base, operation.base, operation.head, responses)
    : null;
  if (compared?.need) return fetch([compared.need]);
  if (compared && compared.mergeBase) {
    const outside = linesOutsideTheDiff(lines, compared);
    if (outside.length > 0) {
      const shown = outside.slice(0, 3).join("; ");
      const more = outside.length > 3 ? `; and ${outside.length - 3} more` : "";
      return fail(
        "failed",
        `GitHub would refuse ${outside.length === 1 ? "a comment" : "these comments"}: ${shown}${more}. Nothing was sent. Deselect or rewrite the finding; it was not moved anywhere else.`,
      );
    }
  }

  // The review's body: the summary, then every finding that is not a comment on
  // a line. GitHub reviews have no file-level comments, so a finding on a file
  // is sent here under the file's path, never as something it was not.
  const parts = [];
  if (operation.summary) parts.push(operation.summary);
  for (const found of findings) {
    if (found.kind === "comparison") parts.push(found.text);
  }
  for (const found of findings) {
    if (found.kind === "file") parts.push(`On the file \`${found.path}\`:\n${found.text}`);
  }
  const body = parts.join("\n\n");
  const comments = lines.map((found) => ({
    path: found.path,
    line: found.line,
    side: found.side === "original" ? "LEFT" : "RIGHT",
    body: found.text,
  }));
  const events = { comment: "COMMENT", approve: "APPROVE", "request-changes": "REQUEST_CHANGES" };
  const event = events[operation.verdict];
  if (!event) return fail("failed", "GitHub does not take that verdict.");
  return answer(generation, provider, {
    schema: WRITE_SCHEMA,
    write: {
      method: "POST",
      path: `${base}/pulls/${number}/reviews`,
      body: {
        commit_id: operation.head,
        event,
        ...(body ? { body } : {}),
        ...(comments.length > 0 ? { comments } : {}),
      },
      accept: JSON_ACCEPT,
      destination: `Review on ${owner}/${repo}#${number} on GitHub`,
      account: login || "the connected account",
    },
  });
}

// Says which review GitHub created from an accepted submission.
function describeSubmitted(generation, provider, responses) {
  const fail = (message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind: "failed", message });
  const written = responses.get("written");
  if (!written || typeof written.text !== "string") {
    return fail("GitHub's answer to the review could not be read.");
  }
  const created = parse(written);
  if (created.id == null) return fail("GitHub's answer to the review named no review.");
  return answer(generation, provider, {
    schema: SUBMITTED_SCHEMA,
    submitted: {
      id: String(created.id),
      ...(created.html_url ? { url: shorten(created.html_url, 300).replace(/\s/g, "") } : {}),
    },
  });
}

// Lists the open pull requests of `repository` whose review is requested from
// the connected account: one search. The host reads it with the account's
// credential; without an account the question has no answer (`@me` is nobody),
// which is said as "account required", not as an empty list.
function readWaiting(generation, provider, repository, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const match = typeof repository === "string" ? REPOSITORY_URL.exec(repository) : null;
  if (!match) return fail("failed", "That address is not a GitHub repository.");
  const [, owner, name] = match;
  const search = responses.get("waiting");
  if (!search) {
    const query = `is:pr is:open review-requested:@me repo:${owner}/${name}`;
    return answer(generation, provider, {
      schema: FETCH_SCHEMA,
      requests: [
        {
          id: "waiting",
          path: `/search/issues?q=${encodeURIComponent(query)}&per_page=${MAX_WAITING}`,
          accept: JSON_ACCEPT,
        },
      ],
    });
  }
  if (!search.authenticated) {
    return fail(
      "account-required",
      "GitHub needs an account to say which pull requests wait for your review.",
    );
  }
  const refused = refusal(generation, provider, search, "list of pull requests");
  if (refused) return refused;
  const found = parse(search);
  const waiting = (Array.isArray(found.items) ? found.items : [])
    .filter((item) => item && item.pull_request && typeof item.html_url === "string")
    .slice(0, MAX_WAITING)
    .map((item) => [
      shorten(item.html_url, 300).replace(/\s/g, ""),
      item.number,
      shorten(item.title, 200) || `Pull request ${item.number}`,
      shorten(item.user && item.user.login, 100) || "unknown",
    ]);
  return answer(generation, provider, { schema: WAITING_SCHEMA, waiting });
}

// Finds the open pull request whose head is `branch` of `repository`: one read
// of the repository's own pull requests. The branch is untrusted text: it is
// encoded as one query value, so it can neither leave the path nor add a
// parameter. `head={owner}:{branch}` matches pull requests whose head
// repository belongs to `owner`, that is, the same repository's; a pull request
// from a fork has the fork owner's login there and is not found.
function readBranchPull(generation, provider, repository, branch, responses) {
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  const match = typeof repository === "string" ? REPOSITORY_URL.exec(repository) : null;
  if (!match) return fail("failed", "That address is not a GitHub repository.");
  if (typeof branch !== "string" || branch === "") return fail("failed", "That is not a branch name.");
  const [, owner, name] = match;
  const found = responses.get("branch-pull");
  if (!found) {
    const head = encodeURIComponent(`${owner}:${branch}`);
    return answer(generation, provider, {
      schema: FETCH_SCHEMA,
      requests: [
        {
          id: "branch-pull",
          path: `/repos/${encodeURIComponent(owner)}/${encodeURIComponent(name)}/pulls?state=open&head=${head}&per_page=${MAX_BRANCH_PULLS}`,
          accept: JSON_ACCEPT,
        },
      ],
    });
  }
  const refused = refusal(generation, provider, found, "list of pull requests");
  if (refused) return refused;
  const items = parse(found);
  // `head` filters by the head repository's owner only: a pull request from
  // another repository of the same owner names the same `owner:branch`.
  const repositoryName = `${owner}/${name}`.toLowerCase();
  const pull = (Array.isArray(items) ? items : []).find(
    (item) =>
      item &&
      item.state === "open" &&
      typeof item.html_url === "string" &&
      item.head &&
      item.head.ref === branch &&
      item.head.repo &&
      typeof item.head.repo.full_name === "string" &&
      item.head.repo.full_name.toLowerCase() === repositoryName,
  );
  return answer(generation, provider, {
    schema: BRANCH_PULL_SCHEMA,
    pull: pull
      ? [
          shorten(pull.html_url, 300).replace(/\s/g, ""),
          pull.number,
          shorten(pull.title, 200) || `Pull request ${pull.number}`,
          shorten(pull.user && pull.user.login, 100) || "unknown",
        ]
      : null,
    head: pull && pull.head && /^[0-9a-f]{40,64}$/i.test(pull.head.sha) ? pull.head.sha : null,
  });
}

function provide(generation, provider, operationText, responsesText, _cx) {
  if (provider !== PROVIDER) throw new Error(`unknown forge provider ${provider}`);
  const operation = JSON.parse(operationText);
  const responses = new Map(JSON.parse(responsesText).map((response) => [response.id, response]));
  switch (operation.kind) {
    case "open":
      return openPullRequest(generation, provider, operation.url, operation.pinned ?? null, responses);
    case "threads":
      return readThreads(generation, provider, operation.url, responses);
    case "reply":
      return prepareReply(generation, provider, operation.url, operation.thread, operation.text, responses);
    case "written":
      return describeWritten(generation, provider, responses);
    case "submit":
      return prepareSubmission(generation, provider, operation.url, operation, responses);
    case "submitted":
      return describeSubmitted(generation, provider, responses);
    case "revisions":
      return checkRevisions(generation, provider, operation.url, responses);
    case "list":
      return readWaiting(generation, provider, operation.repository, responses);
    case "pull":
      return readBranchPull(generation, provider, operation.repository, operation.branch, responses);
    case "commits":
      return readCommits(generation, provider, operation.url, operation.pinned ?? null, responses);
    default:
      return answer(generation, provider, {
        schema: FAILURE_SCHEMA,
        kind: "failed",
        message: "GitHub does not do that.",
      });
  }
}

export default class GitHubProvider extends View {
  init(_props, _cx) {
    // This plugin draws nothing of its own: it only answers the host.
    declare_headless();
    this.token = register_forge_provider(PROVIDER, PROVIDER_TITLE, {
      operations: ["list", "open", "threads", "reply", "revisions", "commits", "submit", "pull"],
      // Its `list` is the pull requests waiting in a repository, not a source
      // to browse.
      source: false,
      verdicts: ["comment", "approve", "request-changes"],
      hosts: HOSTS,
      api: API,
    });
    this.provide = provide;
  }

  render(_cx) {
    return div().child(new ForgeReviews(PROVIDER, this.token, this.provide));
  }
}
