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
// Opening a pull request takes three rounds:
//   1. the pull request itself (title, description, base and head revisions);
//   2. the comparison of those two revisions (the merge base and changed files);
//   3. the content of each changed file on each side.
//
// A request may name `pinned` revisions: the base and head a reviewer already
// read. Rounds 2 and 3 then use those revisions, not the ones the pull request
// has now, so a pull request that moved on is shown as it was read. Round 1 is
// still made for the title, the description and the current revisions, which
// the review states as "Current base" and "Current head" beside the pinned ones.
//
// Operations this provider does not declare (listing, threads, replies,
// verdicts) are not offered by the host; they are future operations on this same
// contract and need no change to how a request is made.
import { View, div } from "gpui-kit";
import { ForgeReviews } from "proofread-native";
import { declare_headless, register_forge_provider } from "proofread";

const PROVIDER = "github";
const PROVIDER_TITLE = "GitHub";
const API = "https://api.github.com";
const HOSTS = ["github.com", "www.github.com"];

const RESULT_SCHEMA = "proofread.forge-reviews/2";
const FETCH_SCHEMA = "proofread.forge-fetch/1";
const FAILURE_SCHEMA = "proofread.forge-failure/1";

const JSON_ACCEPT = "application/vnd.github+json";
const RAW_ACCEPT = "application/vnd.github.raw+json";

// The contract's own bounds; text over them is shortened here, with a note,
// rather than refused by the host.
const MAX_TITLE = 120;
const MAX_DESCRIPTION = 7800;
const MAX_CONTEXT = 200;
const MAX_FILES = 100;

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
  if (!moved && pr.changed_files > MAX_FILES) {
    return fail(
      "failed",
      `This pull request changes ${pr.changed_files} files; Proofread opens at most ${MAX_FILES} for now.`,
    );
  }

  // Round 2: the comparison, which names the merge base and the changed files.
  const comparison = responses.get("compare");
  if (!comparison) {
    return fetch([
      {
        id: "compare",
        path: `${base}/compare/${baseSha}...${headSha}?per_page=100`,
        accept: JSON_ACCEPT,
      },
    ]);
  }
  const compareRefusal = refusal(generation, provider, comparison, "comparison");
  if (compareRefusal) return compareRefusal;
  const compared = parse(comparison);
  const mergeBase = compared.merge_base_commit.sha;
  const changed = compared.files ?? [];
  if (moved && changed.length >= MAX_FILES) {
    return fail(
      "failed",
      `These revisions may change more than ${MAX_FILES} files; Proofread opens at most ${MAX_FILES} for now.`,
    );
  }
  if (!moved && changed.length < pr.changed_files) {
    return fail(
      "failed",
      `GitHub listed ${changed.length} of the ${pr.changed_files} changed files; the rest cannot be shown yet.`,
    );
  }

  // Round 3: each changed file's content at the merge base and at the head.
  const sides = changed.map((file, index) => {
    const status = file.status;
    const hasOriginal = status !== "added" && status !== "copied";
    const hasModified = status !== "removed";
    const originalPath = file.previous_filename ?? file.filename;
    return {
      file,
      original: hasOriginal
        ? { id: `o${index}`, path: `${base}/contents/${encodePath(originalPath)}?ref=${mergeBase}` }
        : null,
      modified: hasModified
        ? { id: `m${index}`, path: `${base}/contents/${encodePath(file.filename)}?ref=${headSha}` }
        : null,
    };
  });
  const wanted = sides
    .flatMap((side) => [side.original, side.modified])
    .filter((side) => side !== null);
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
            id,
            original: { id: mergeBase, label: `${shorten(baseName, 80)}@${mergeBase.slice(0, 7)}` },
            modified: { id: headSha, label: `${shorten(headName, 80)}@${headSha.slice(0, 7)}` },
            files: sides.map((side) => ({
              path: side.file.filename,
              // A renamed file names the path it had, so the reader shows a
              // rename instead of a modification at the new path.
              ...(side.file.status === "renamed" && side.file.previous_filename
                ? { original_path: side.file.previous_filename }
                : {}),
              original: side.original ? { response: side.original.id } : null,
              modified: side.modified ? { response: side.modified.id } : null,
            })),
          },
        ],
      },
    ],
  });
}

function provide(generation, provider, operationText, responsesText, _cx) {
  if (provider !== PROVIDER) throw new Error(`unknown forge provider ${provider}`);
  const operation = JSON.parse(operationText);
  const responses = new Map(JSON.parse(responsesText).map((response) => [response.id, response]));
  if (operation.kind !== "open") {
    return answer(generation, provider, {
      schema: FAILURE_SCHEMA,
      kind: "failed",
      message: "GitHub opens a pull request from its address.",
    });
  }
  return openPullRequest(generation, provider, operation.url, operation.pinned ?? null, responses);
}

export default class GitHubProvider extends View {
  init(_props, _cx) {
    // This plugin draws nothing of its own: it only answers the host.
    declare_headless();
    this.token = register_forge_provider(PROVIDER, PROVIDER_TITLE, {
      operations: ["open"],
      hosts: HOSTS,
      api: API,
    });
    this.provide = provide;
  }

  render(_cx) {
    return div().child(new ForgeReviews(PROVIDER, this.token, this.provide));
  }
}
