// Proofread's bundled GitHub provider.
import { View, div } from "gpui-kit";
import { ForgeReviews } from "proofread-native";
import { declare_headless, register_forge_provider } from "proofread";

const PROVIDER = "github";
const PROVIDER_TITLE = "GitHub";
const API = "https://api.github.com";
const HOSTS = ["github.com", "www.github.com"];
// The public client id of Proofread's OAuth app on GitHub, with device flow
// enabled. While it is empty the provider declares no sign-in, and the reviewer
// pastes an access token instead.
const SIGN_IN_CLIENT = "";
// Where a person takes the access back. GitHub lists each kind on its own page,
// and which kind a kept token is, is not known here.
const ACCESS_PAGES = [
  ["Fine-grained tokens", "https://github.com/settings/personal-access-tokens"],
  ["Classic tokens", "https://github.com/settings/tokens"],
];
if (SIGN_IN_CLIENT) {
  ACCESS_PAGES.unshift(["Approved apps", "https://github.com/settings/applications"]);
}
// `repo` is the narrowest scope of an OAuth app that reads a private pull
// request and posts a review.
const SIGN_IN = {
  code: "https://github.com/login/device/code",
  token: "https://github.com/login/oauth/access_token",
  client: SIGN_IN_CLIENT,
  scope: "repo",
};

const RESULT_SCHEMA = "proofread.forge-reviews/2";
const THREADS_SCHEMA = "proofread.forge-threads/1";
const WRITE_SCHEMA = "proofread.forge-write/1";
const COMMENT_SCHEMA = "proofread.forge-comment/1";
const ACTED_SCHEMA = "proofread.forge-acted/1";
const SUBMITTED_SCHEMA = "proofread.forge-submitted/1";
const REVISIONS_SCHEMA = "proofread.forge-revisions/1";
const COMMITS_SCHEMA = "proofread.forge-commits/1";
const ACCOUNT_SCHEMA = "proofread.forge-account/1";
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
// many are read (its list of a pull request's commits stops at 250 too).
const COMMIT_PAGE = 100;
const MAX_COMMITS = 250;
const MAX_COMMIT_MESSAGE = 4000;
const MAX_COMMIT_MESSAGES = 200000;
// A pull request of up to this many files is read in full when it opens (two
// reads per file, at most 128 reads in one round).
const EAGER_FILES = 40;
const MAX_TREE_DIRS = 24;
const MAX_PAGES = 5;
const MAX_BODY = 7800;
const MAX_BODY_TOTAL = 300000;

const GRAPHQL = "/graphql";
// Threads per page of GitHub's answer about their state, and comments of each
// thread that are described; a comment past them has no "edited" and no
// reaction of the reviewer's own.
const STATE_PAGE = 100;
const STATE_COMMENTS = 50;
// Comments whose reactions are read with names.
const MAX_NAMED = 100;
const REACTION_NAMES = 10;
// GitHub's own names of its reactions, with the sign and the word for each, and
// the name its REST answers use.
const REACTIONS = [
  ["THUMBS_UP", "\u{1F44D}", "thumbs up", "+1"],
  ["THUMBS_DOWN", "\u{1F44E}", "thumbs down", "-1"],
  ["LAUGH", "\u{1F604}", "laugh", "laugh"],
  ["HOORAY", "\u{1F389}", "hooray", "hooray"],
  ["CONFUSED", "\u{1F615}", "confused", "confused"],
  ["HEART", "\u{2764}\u{FE0F}", "heart", "heart"],
  ["ROCKET", "\u{1F680}", "rocket", "rocket"],
  ["EYES", "\u{1F440}", "eyes", "eyes"],
];
// What an access token needs. GitHub documents no permission for resolving a
// thread. Tried on 2026-12-18 by the author of a pull request: with "Contents:
// read-only" GitHub refused to resolve, with "read and write" it did.
const TOKEN_NOTE =
  "A fine-grained token needs \u201cPull requests: read and write\u201d and \u201cContents: read-only\u201d. Only resolving threads needs \u201cContents: read and write\u201d, which also lets the token push code. A classic token needs \u201crepo\u201d.";

const REPOSITORY_URL = /^https?:\/\/(?:www\.)?github\.com\/([^/\s?#]+)\/([^/\s?#]+)\/?$/i;
const WAITING_SCHEMA = "proofread.forge-waiting/1";
// The contract's bound on a waiting list.
const MAX_WAITING = 50;
const BRANCH_PULL_SCHEMA = "proofread.forge-branch-pull/1";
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

function fnv(text) {
  let hash = 0x811c9dc5;
  for (const char of text) {
    hash ^= char.codePointAt(0);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

// One changed file of a large pull request as a compact row (an object per
// file would spend the script runtime's allowance of 1024 object keys on a few
// hundred files).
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

// The `{sha}:{dir}` form is not in GitHub's documentation: when a directory
// read of it answers 404 or 422, the side is read again with the documented
// recursive request.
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

// GitHub's words for a token that may see the repository but not this part of it.
function lacksPermission(response) {
  return typeof response.text === "string" && response.text.includes("Resource not accessible by");
}

// GitHub's own sentence, for a refusal that is about the token and not about what
// was read. An organisation's rules (single sign-on, approval of apps and
// tokens) are told only there.
function said(response) {
  try {
    const message = shorten(JSON.parse(response.text).message, 300);
    return message ? ` It said: ${message}${/[.!?]$/.test(message) ? "" : "."}` : "";
  } catch {
    return "";
  }
}

function isRateLimited(response) {
  return response.status === 429 || (response.status === 403 && /rate limit/i.test(response.text ?? ""));
}

// GitHub answers 404 for a private repository it will not show you, so an
// anonymous 404 cannot honestly be called "not found".
function refusal(generation, provider, response, what) {
  const status = response.status;
  if (status === 200) return null;
  const fail = (kind, message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind, message });
  if (isRateLimited(response)) {
    return fail("unavailable", `GitHub takes no more requests for now (HTTP ${status}). Try again later.`);
  }
  if (status === 401 || status === 403) {
    if (status === 403 && response.authenticated && lacksPermission(response)) {
      return fail(
        "account-limited",
        `The connected account\u2019s token is missing a permission to read this ${what} (HTTP 403). A fine-grained token needs \u201cPull requests: read and write\u201d and \u201cContents: read-only\u201d, which you can add to it on GitHub.`,
      );
    }
    if (status === 403 && response.authenticated) {
      return fail(
        "account-limited",
        `GitHub does not let the connected account read this ${what} (HTTP 403).${said(response)}`,
      );
    }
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
  if (status >= 500) {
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

// Pages are of *commits*; the changed files are on the first page only.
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

  const pull = responses.get("pull");
  if (!pull) {
    return fetch([{ id: "pull", path: `${base}/pulls/${number}`, accept: JSON_ACCEPT }]);
  }
  const pullRefusal = refusal(generation, provider, pull, "pull request");
  if (pullRefusal) return pullRefusal;
  const pr = parse(pull);
  const baseSha = pinned ? pinned.base : pr.base.sha;
  const headSha = pinned ? pinned.head : pr.head.sha;
  // The pull request's own file count describes its current revisions; it says
  // nothing about the revisions of a pull request that has moved on.
  const moved = Boolean(pinned) && (pinned.base !== pr.base.sha || pinned.head !== pr.head.sha);
  if (!moved && pr.changed_files > MAX_FILES) return tooLarge(generation, provider, pr.changed_files);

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

  // The file modes of the changed files on each side (GitHub's comparison names
  // none): the Git trees of the merge base and of the head.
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

function reactionCounts(raw) {
  return REACTIONS.map(([key, , , rest]) => ({ key, count: raw.reactions?.[rest] ?? 0 })).filter(
    (reaction) => reaction.count > 0,
  );
}

// A comment of a thread: what REST said of it, with what GraphQL added where
// the comment is in its answer.
function threadComment(raw, budget, more) {
  const said = more?.comments.get(String(raw.id));
  const names = more?.names.get(raw.node_id);
  const reactions = reactionCounts(raw).map((reaction) => ({
    ...reaction,
    ...(said?.mine.has(reaction.key) ? { mine: true } : {}),
    ...(names?.get(reaction.key)?.length ? { names: names.get(reaction.key) } : {}),
  }));
  return {
    ...commentOf(raw, budget),
    ...(raw.node_id ? { handle: String(raw.node_id) } : {}),
    ...(said?.edited ? { edited: true } : {}),
    ...(reactions.length ? { reactions } : {}),
    ...(said?.mayReact && raw.node_id ? { may_react: true } : {}),
  };
}

function lineAnchor(side, start, line, revision) {
  if (!line || !revision) return null;
  return { side, ...(start && start < line ? { start } : {}), line, revision: String(revision) };
}

function threadLocation(raw) {
  if (raw.subject_type === "file" || (raw.line == null && raw.original_line == null)) {
    return { kind: "file", path: shorten(raw.path, 200) };
  }
  const side = raw.side === "LEFT" ? "original" : "modified";
  // A range that starts on the other side has no one set of lines.
  const oneSide = raw.start_side == null || raw.start_side === raw.side;
  const original = lineAnchor(
    side,
    oneSide ? (raw.original_start_line ?? raw.start_line) : null,
    raw.original_line ?? raw.line,
    raw.original_commit_id ?? raw.commit_id,
  );
  if (!original) return { kind: "file", path: shorten(raw.path, 200) };
  return {
    kind: "line",
    path: shorten(raw.path, 200),
    current: lineAnchor(side, oneSide ? raw.start_line : null, raw.line, raw.commit_id),
    original,
  };
}

const STATE_QUERY = `query($owner: String!, $repo: String!, $number: Int!, $after: String, $threads: Int!, $comments: Int!) {
  repository(owner: $owner, name: $repo) {
    pullRequest(number: $number) {
      author { __typename login }
      reviewThreads(first: $threads, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id isResolved resolvedBy { login } viewerCanResolve viewerCanUnresolve
          comments(first: $comments) {
            nodes {
              fullDatabaseId lastEditedAt viewerCanReact
              reactionGroups { content viewerHasReacted }
            }
          }
        }
      }
    }
  }
}`;

const NAMES_QUERY = `query($ids: [ID!]!, $names: Int!) {
  nodes(ids: $ids) {
    id
    ... on PullRequestReviewComment {
      reactionGroups {
        content
        reactors(first: $names) { nodes { ... on User { login } ... on Bot { login } } }
      }
    }
  }
}`;

// GitHub answers a GraphQL request it refuses with 200 and `errors`.
function graphqlData(response) {
  if (!response || response.status !== 200 || typeof response.text !== "string") return null;
  try {
    const parsed = JSON.parse(response.text);
    return parsed.errors?.length ? null : (parsed.data ?? null);
  } catch {
    return null;
  }
}

function stateOf(thread) {
  const by = shorten(thread.resolvedBy?.login, 100);
  return {
    handle: String(thread.id),
    resolved: thread.isResolved === true,
    ...(by ? { by } : {}),
    may_change: (thread.isResolved ? thread.viewerCanUnresolve : thread.viewerCanResolve) === true,
  };
}

// What only GraphQL says of the threads, and only to an account: which are
// resolved, what was edited, and which reactions are the reviewer's. Whatever
// of it could not be read is left out, and the host shows it as not known.
function readMore(match, reactedTo, responses) {
  const [, owner, repo, number] = match;
  const more = { author: null, states: new Map(), comments: new Map(), names: new Map() };
  const wanted = [];
  let after = null;
  for (let page = 1; page <= MAX_PAGES; page += 1) {
    const id = `state${page}`;
    if (!responses.has(id)) {
      wanted.push({
        id,
        path: GRAPHQL,
        accept: JSON_ACCEPT,
        query: STATE_QUERY,
        variables: {
          owner,
          repo,
          number: Number(number),
          after,
          threads: STATE_PAGE,
          comments: STATE_COMMENTS,
        },
      });
      break;
    }
    const pull = graphqlData(responses.get(id))?.repository?.pullRequest;
    if (!pull) break;
    // REST, which the comments come from, ends an app's name in [bot].
    const login = pull.author?.login;
    const app = login && pull.author.__typename === "Bot" && !login.endsWith("[bot]");
    more.author = (app ? `${login}[bot]` : login) ?? more.author;
    for (const thread of pull.reviewThreads?.nodes ?? []) {
      const comments = thread?.comments?.nodes ?? [];
      const root = comments[0]?.fullDatabaseId;
      if (root == null) continue;
      more.states.set(String(root), stateOf(thread));
      for (const comment of comments) {
        more.comments.set(String(comment.fullDatabaseId), {
          edited: comment.lastEditedAt != null,
          mayReact: comment.viewerCanReact === true,
          mine: new Set(
            (comment.reactionGroups ?? [])
              .filter((group) => group.viewerHasReacted)
              .map((group) => group.content),
          ),
        });
      }
    }
    after = pull.reviewThreads?.pageInfo?.hasNextPage ? pull.reviewThreads.pageInfo.endCursor : null;
    if (!after) break;
  }
  if (reactedTo.length > 0) {
    if (!responses.has("names")) {
      wanted.push({
        id: "names",
        path: GRAPHQL,
        accept: JSON_ACCEPT,
        query: NAMES_QUERY,
        variables: { ids: reactedTo.slice(0, MAX_NAMED), names: REACTION_NAMES },
      });
    }
    for (const node of graphqlData(responses.get("names"))?.nodes ?? []) {
      if (!node?.reactionGroups) continue;
      more.names.set(
        node.id,
        new Map(
          node.reactionGroups.map((group) => [
            group.content,
            (group.reactors?.nodes ?? []).map((who) => shorten(who?.login, 100)).filter(Boolean),
          ]),
        ),
      );
    }
  }
  return { more, wanted };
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
  // Asked beside the second round of lists, so a long discussion takes no more
  // rounds for it.
  let more = null;
  if (responses.get("rc1")?.authenticated && read.rc.items.length > 0) {
    // The names are asked for once, when every comment is known.
    const reacted = read.rc.wanted
      ? []
      : read.rc.items.filter((raw) => raw.node_id && reactionCounts(raw).length > 0);
    const asked = readMore(match, reacted.map((raw) => String(raw.node_id)), responses);
    more = asked.more;
    wanted.push(...asked.wanted);
  }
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
      roots.set(raw.id, { raw, comments: [threadComment(raw, budget, more)] });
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
    thread.comments.push(threadComment(raw, budget, more));
  }
  const threads = order.map((id) => {
    const thread = roots.get(id);
    return {
      root: String(id),
      location: threadLocation(thread.raw),
      comments: thread.comments.slice(0, 200),
      ...(more?.states.has(String(id)) ? { state: more.states.get(String(id)) } : {}),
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
    ...(more?.author ? { author: shorten(more.author, 100) } : {}),
    // As text: the runtime lets one answer hold 1024 field names in all.
    threads: JSON.stringify(threads),
    conversation: JSON.stringify(conversation),
    truncated: cut,
  });
}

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
// runtime's allowance of 1024 object keys on a few hundred commits).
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

function describeWritten(generation, provider, responses) {
  const fail = (message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind: "failed", message });
  const written = responses.get("written");
  if (!written || typeof written.text !== "string") {
    return fail("GitHub's answer to the reply could not be read.");
  }
  return answer(generation, provider, {
    schema: COMMENT_SCHEMA,
    comment: {
      ...threadComment(parse(written), { left: MAX_BODY_TOTAL }, null),
      // Whoever could post it can react to it.
      may_react: true,
    },
  });
}

const RESOLVE = (field) => `mutation($thread: ID!) {
  ${field}(input: {threadId: $thread}) {
    thread { id isResolved resolvedBy { login } viewerCanResolve viewerCanUnresolve }
  }
}`;

const REACT = (field) => `mutation($comment: ID!, $reaction: ReactionContent!) {
  ${field}(input: {subjectId: $comment, content: $reaction}) {
    subject { id reactionGroups { content viewerHasReacted reactors { totalCount } } }
  }
}`;

function prepareAct(generation, provider, operation) {
  const resolve = operation.kind === "resolve";
  const query = resolve
    ? RESOLVE(operation.resolved ? "resolveReviewThread" : "unresolveReviewThread")
    : REACT(operation.add ? "addReaction" : "removeReaction");
  const variables = resolve
    ? { thread: operation.thread }
    : { comment: operation.comment, reaction: operation.reaction };
  return answer(generation, provider, {
    schema: WRITE_SCHEMA,
    write: {
      method: "POST",
      path: GRAPHQL,
      body: { query, variables },
      accept: JSON_ACCEPT,
      destination: resolve ? "A thread on GitHub" : "A comment on GitHub",
    },
  });
}

function describeActed(generation, provider, operation, responses) {
  const fail = (message) =>
    answer(generation, provider, { schema: FAILURE_SCHEMA, kind: "failed", message });
  const unreadable = "GitHub's answer could not be read, so it is not known whether it made the change.";
  let parsed;
  try {
    parsed = parse(responses.get("acted"));
  } catch {
    return fail(unreadable);
  }
  const [error] = parsed.errors ?? [];
  if (error) {
    const said = shorten(error.message, 200);
    const why = said ? ` It said: ${said}` : "";
    if (error.type === "FORBIDDEN" || error.type === "INSUFFICIENT_SCOPES") {
      const token =
        operation.of === "resolve"
          ? " Resolving takes write access to the repository, or being the author of the pull request. A fine-grained token needs \u201cContents: read and write\u201d for it."
          : "";
      return fail(`GitHub refused this for the connected account.${token}${why}`);
    }
    return fail(`GitHub did not make the change.${why}`);
  }
  if (operation.of === "resolve") {
    const thread = (parsed.data?.resolveReviewThread ?? parsed.data?.unresolveReviewThread)?.thread;
    return thread?.id
      ? answer(generation, provider, { schema: ACTED_SCHEMA, state: stateOf(thread) })
      : fail(unreadable);
  }
  const subject = (parsed.data?.addReaction ?? parsed.data?.removeReaction)?.subject;
  if (!subject?.reactionGroups) return fail(unreadable);
  const known = new Set(REACTIONS.map(([key]) => key));
  return answer(generation, provider, {
    schema: ACTED_SCHEMA,
    reactions: subject.reactionGroups
      .map((group) => ({
        key: group.content,
        count: group.reactors?.totalCount ?? 0,
        mine: group.viewerHasReacted === true,
      }))
      .filter((reaction) => reaction.count > 0 && known.has(reaction.key)),
  });
}

// The lines of one file's diff that a review comment may be placed on, from the
// `patch` GitHub gives for it. GitHub refuses a comment on any other line.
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

// A file whose diff GitHub did not give (large or binary files come with no
// `patch`) cannot be checked beforehand, so its comments are sent as they are.
function linesOutsideTheDiff(findings, compared) {
  const files = new Map(compared.files.map((file) => [file.filename, file]));
  // A comparison that lists exactly 300 files may have been cut off: a file it
  // does not list may still be in the pull request.
  const complete = compared.files.length < MAX_FILES;
  const outside = [];
  for (const found of findings) {
    if (found.kind !== "line") continue;
    const file = files.get(found.path);
    const first = found.start ?? found.line;
    const run = first < found.line;
    const where = run ? `lines ${first}–${found.line}` : `line ${found.line}`;
    const place = `${found.path} ${where} (${found.side} side, “${shorten(found.text, 40)}”)`;
    if (!file) {
      if (complete) outside.push(`${place}: the pull request does not change this file`);
      continue;
    }
    if (typeof file.patch !== "string") continue;
    const lines = diffLines(file.patch);
    const known = found.side === "original" ? lines.left : lines.right;
    let missing = false;
    for (let line = first; line <= found.line; line += 1) missing ||= !known.has(line);
    if (missing) {
      const which = run ? "not all of those lines are" : "that line is not";
      outside.push(`${place}: ${which} in GitHub's diff of this pull request`);
    }
  }
  return outside;
}

function sideOf(found) {
  return found.side === "original" ? "LEFT" : "RIGHT";
}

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

  // GitHub reviews have no file-level comments, so a finding on a file is sent
  // here under the file's path, never as something it was not.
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
    ...(found.start ? { start_line: found.start, start_side: sideOf(found) } : {}),
    line: found.line,
    side: sideOf(found),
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
  if (search.status === 422) {
    // So it answers for a repository that the account may not see.
    return fail(
      "account-limited",
      "GitHub does not let the connected account list the pull requests of this repository (HTTP 422).",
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
  // True when GitHub ran out of time before it had looked everywhere.
  const incomplete = found.incomplete_results === true;
  return answer(generation, provider, { schema: WAITING_SCHEMA, waiting, incomplete });
}

// The branch is untrusted text: it is encoded as one query value, so it can
// neither leave the path nor add a parameter. `head={owner}:{branch}` matches
// pull requests whose head repository belongs to `owner`; a pull request from a
// fork has the fork owner's login there and is not found.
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

function readAccount(generation, provider, responses) {
  const user = responses.get("user");
  if (!user) {
    return answer(generation, provider, {
      schema: FETCH_SCHEMA,
      requests: [{ id: "user", path: "/user", accept: JSON_ACCEPT }],
    });
  }
  const refused = refusal(generation, provider, user, "profile");
  if (refused) return refused;
  return answer(generation, provider, {
    schema: ACCOUNT_SCHEMA,
    login: shorten(parse(user).login, 100),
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
    case "resolve":
    case "react":
      return prepareAct(generation, provider, operation);
    case "acted":
      return describeActed(generation, provider, operation, responses);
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
    case "account":
      return readAccount(generation, provider, responses);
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
    declare_headless();
    const options = {
      operations: ["list", "open", "threads", "reply", "resolve", "react", "revisions", "commits", "submit", "pull", "account"],
      reactions: REACTIONS.map(([key, sign, name]) => [key, sign, name]),
      token_note: TOKEN_NOTE,
      access_pages: ACCESS_PAGES,
      // Its `list` is the pull requests waiting in a repository, not a source
      // to browse.
      source: false,
      verdicts: ["comment", "approve", "request-changes"],
      hosts: HOSTS,
      api: API,
    };
    if (SIGN_IN_CLIENT) {
      options.sign_in = SIGN_IN;
    }
    this.token = register_forge_provider(PROVIDER, PROVIDER_TITLE, options);
    this.provide = provide;
  }

  render(_cx) {
    return div().child(new ForgeReviews(PROVIDER, this.token, this.provide));
  }
}
