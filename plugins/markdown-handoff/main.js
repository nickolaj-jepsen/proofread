// Proofread's bundled Markdown handoff formatter.
import { View, div } from "gpui-kit";
import { HandoffFormatter } from "proofread-native";
import {
  claim_settings,
  declare_headless,
  read_setting,
  register_handoff_format,
} from "proofread";

const FORMAT = "markdown";
const FORMAT_TITLE = "Markdown";
const MEDIA_TYPE = "text/markdown";
const REQUEST_SCHEMA = "proofread.handoff-request/1";
const DOCUMENT_SCHEMA = "proofread.handoff-document/1";
const CONTRACT = 1;

function clean(value) {
  const text = String(value ?? "").replace(/\r\n?/g, "\n");
  let out = "";
  for (const ch of text) {
    const code = ch.codePointAt(0);
    const control = code < 0x20 || (code >= 0x7f && code <= 0x9f);
    const nonCharacter = code === 0xfffe || code === 0xffff;
    out += (control && ch !== "\n" && ch !== "\t") || nonCharacter ? "�" : ch;
  }
  return out;
}

function longestRun(text) {
  let longest = 0;
  for (const run of text.match(/`+/g) ?? []) longest = Math.max(longest, run.length);
  return longest;
}

// A one-line fact as a code span that the value cannot close. A value that
// starts or ends with a backtick or a space is padded by one space, which a
// Markdown reader strips again.
function inline(value) {
  const text = clean(value).replace(/[\n\t]+/g, " ");
  const fence = "`".repeat(longestRun(text) + 1);
  const pad = text === "" || /^[` ]|[` ]$/.test(text) ? " " : "";
  return `${fence}${pad}${text}${pad}${fence}`;
}

// Every line of `text` quoted, so nothing in it can leave the quotation.
function quote(value) {
  return clean(value)
    .split("\n")
    .map((line) => (line === "" ? ">" : `> ${line}`))
    .join("\n");
}

// A fenced block that no line of `lines` can close.
function block(lines, info) {
  const body = lines.join("\n");
  const fence = "`".repeat(Math.max(3, longestRun(body) + 1));
  return `${fence}${info}\n${body}\n${fence}`;
}

function slug(value) {
  return (
    clean(value)
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40)
      .replace(/-+$/g, "") || "review"
  );
}

function plural(count, one, many) {
  return count === 1 ? `1 ${one}` : `${count} ${many}`;
}

function describeRepository(repository) {
  const lines = [];
  if (repository.kind === "pull-request") {
    lines.push(`- Forge: ${inline(repository.forge)}`);
    lines.push(`- Repository: ${inline(repository.repository)}`);
    if (repository.number !== null && repository.number !== undefined) {
      lines.push(`- Pull request: #${Number(repository.number)} ${inline(repository.title)}`);
    } else {
      lines.push(`- Pull request: ${inline(repository.title)}`);
    }
    if (repository.url) lines.push(`- Address: ${inline(repository.url)}`);
    return lines;
  }
  lines.push(`- Repository: ${inline(repository.name)} (a local repository, with no forge)`);
  if (repository.remotes.length === 0) {
    lines.push(
      "- Remotes: none. The repository has no remote, so the commit ids below are the " +
        "only way to identify the content; they exist in the reviewer's copy.",
    );
  } else {
    lines.push("- Remotes:");
    for (const remote of repository.remotes) {
      lines.push(`  - ${inline(remote.name)}: ${inline(remote.url)}`);
    }
  }
  lines.push(
    "- Local path: not included. It is private to the reviewer's device and would not help " +
      "you find the repository; use the remotes and the commit ids.",
  );
  return lines;
}

// No reference has a space in its name: this is the host's name for files that
// were never committed, whose ids the recipient's Git does not have.
function isUncommitted(revisions) {
  return /^uncommitted changes( in |$)/.test(revisions.head.name);
}

function describeRevisions(revisions) {
  const lines = [];
  const mergeBased = revisions.comparison === "merge-base-to-head";
  lines.push(
    mergeBased
      ? "- Comparison read: from the merge base to the head, which is what the head proposes " +
          "since it left the base."
      : "- Comparison read: tip to tip, the base and the head exactly as they stand.",
  );
  lines.push(`- Base: ${inline(revisions.base.name)} at ${inline(revisions.base.id)}`);
  const uncommitted = isUncommitted(revisions);
  lines.push(
    uncommitted
      ? `- Head: ${inline(revisions.head.name)}: files on disk, staged or not, that no commit holds.`
      : `- Head: ${inline(revisions.head.name)} at ${inline(revisions.head.id)}`,
  );
  lines.push(
    revisions.merge_base
      ? `- Merge base: ${inline(revisions.merge_base)}`
      : "- Merge base: none; the base and the head share no common ancestor.",
  );
  if (revisions.since && uncommitted) {
    lines.push(
      "- Range: the reviewer was looking at what changed since they last read these files; the " +
        "base and the head above are the whole review.",
    );
  } else if (revisions.since) {
    const short = clean(revisions.since).replace(/\s+/g, "").slice(0, 7);
    lines.push(
      `- Range: since \`${short}\`. The reviewer had read the head up to ${inline(revisions.since)} ` +
        "and was looking at what came after it; the base and the head above are the whole review.",
    );
  }
  if (uncommitted) {
    const base = clean(revisions.base.id).replace(/\s+/g, "");
    return {
      lines,
      command:
        "In the checkout that was reviewed, this shows its changes as they are now, but not " +
        `untracked files (\`git status\` lists those):\n\n${block([`git diff ${base}`], "sh")}`,
    };
  }
  const from = mergeBased && revisions.merge_base ? revisions.merge_base : revisions.base.id;
  const command = `git diff ${clean(from).replace(/\s+/g, "")} ${clean(revisions.head.id).replace(/\s+/g, "")}`;
  return {
    lines,
    command: `With both commits in a clone, this shows exactly what was reviewed:\n\n${block([command], "sh")}`,
  };
}

function sideWords(side, finding) {
  if (finding && finding.standing === "unmatched") {
    return side === "original"
      ? "the original side of the earlier revisions"
      : "the modified side of the earlier revisions";
  }
  return side === "original"
    ? "the original side (the base of the comparison)"
    : "the modified side (the head of the comparison)";
}

function describeCommits(commits) {
  if (!commits) {
    return ["## Commits", "", "The commits could not be read, so none are listed here."];
  }
  const { listed, missing } = commits;
  const out = [`## Commits (${plural(listed.length, "commit", "commits")}, newest first)`, ""];
  if (listed.length === 0) out.push("The change has no commits of its own.");
  for (const commit of listed) {
    out.push(`- ${inline(commit.id)} ${inline(commit.subject)} by ${inline(commit.author)}`);
  }
  if (missing) out.push("", `There are ${missing} commits that are not listed.`);
  return out;
}

function heading(index, finding, level) {
  const earlier = finding.standing === "unmatched" ? ", as written on earlier revisions" : "";
  if (finding.scope === "comparison") return `${level} ${index}. The whole comparison`;
  if (finding.scope === "file") return `${level} ${index}. File ${inline(finding.path)}${earlier}`;
  return (
    `${level} ${index}. ${linesOf(finding, finding.line, "Line")} of ${inline(finding.path)}, ` +
    (finding.side === "original" ? "original side" : "modified side") +
    earlier
  );
}

// The lines written on where the last of them is `last`: one, or a run.
function linesOf(finding, last, word) {
  const above = finding.start ? Number(finding.line) - Number(finding.start) : 0;
  const end = Number(last);
  return above > 0 ? `${word}s ${end - above} to ${end}` : `${word} ${end}`;
}

// `around` lines on each side of those written on, or as many as there are.
function cut(snippet, around) {
  const start = snippet.focus_start ?? snippet.focus;
  const from = Math.max(0, start - around);
  return {
    first_line: snippet.first_line + from,
    focus_start: start - from,
    focus: snippet.focus - from,
    lines: snippet.lines.slice(from, snippet.focus + around + 1),
  };
}

function snippetBlock(finding, around) {
  const snippet = cut(finding.snippet, around);
  const last = snippet.first_line + snippet.lines.length - 1;
  const width = String(last).length;
  const lines = snippet.lines.map((text, at) => {
    const number = String(snippet.first_line + at).padStart(width, " ");
    const mark = at >= snippet.focus_start && at <= snippet.focus ? ">" : " ";
    return `${mark} ${number} | ${clean(text).replace(/\n/g, " ")}`.replace(/\s+$/, "");
  });
  const shown =
    snippet.lines.length === 1
      ? `Line ${snippet.first_line}`
      : `Lines ${snippet.first_line} to ${last}`;
  return [
    `${shown} of ${inline(finding.path)} on ${sideWords(finding.side, finding)}; ` +
      `\`>\` marks ${linesOf(finding, finding.line, "line")}:`,
    "",
    block(lines, "text"),
  ].join("\n");
}

function describeFinding(index, finding, uncommitted, around, level) {
  const parts = [heading(index, finding, level), "", quote(finding.text)];
  const notes = [];
  if (finding.old_path) {
    notes.push(`The file was renamed; it was ${inline(finding.old_path)} before.`);
  }
  const earlier = finding.written_against;
  const earlierWords = earlier
    ? uncommitted
      ? "written against an earlier version of these files"
      : `written against earlier revisions (base ${inline(earlier.base)}, head ${inline(earlier.head)})`
    : null;
  if (finding.standing === "moved") {
    notes.push(
      `This was ${earlierWords ?? "written before the review was updated"}; the ` +
        `${finding.start ? "lines were" : "line was"} found again in the revisions described ` +
        `above, at ${linesOf(finding, finding.line, "line")} ` +
        `(${finding.start ? "they were" : "it was"} ` +
        `${linesOf(finding, finding.moved_from, "line")}).`,
    );
  } else if (finding.standing === "unmatched") {
    notes.push(
      `This was ${earlierWords ?? "written before the review was updated"} and its ` +
        `${finding.scope === "line" ? (finding.start ? "lines were" : "line was") : "place was"} ` +
        `not found in the revisions ` +
        `described above. ${clean(finding.reason ?? "")} ` +
        (finding.scope === "line"
          ? finding.start
            ? "What follows is the lines as they were when this was written; their numbers and " +
              "side belong to the earlier revisions."
            : "What follows is the line as it was when this was written; its number and side " +
              "belong to the earlier revisions."
          : "The place named is the one it was written on."),
    );
  } else if (earlierWords) {
    notes.push(
      `This was ${earlierWords} and still applies to the revisions described above.`,
    );
  }
  if (notes.length > 0) parts.push("", notes.join("\n\n"));
  if (finding.scope === "line") parts.push("", snippetBlock(finding, around));
  return parts.join("\n");
}

// The files in the order they are first written on, after what is about the
// whole comparison. Without a path: the findings that name no file.
function byFile(findings) {
  const groups = new Map([[null, []]]);
  for (const finding of findings) {
    const path = finding.scope === "comparison" ? null : finding.path;
    if (!groups.has(path)) groups.set(path, []);
    groups.get(path).push(finding);
  }
  return [...groups].filter(([, findings]) => findings.length > 0);
}

function describeFindings(findings, uncommitted, choices) {
  const out = [];
  let index = 0;
  const add = (finding, level) => {
    index += 1;
    out.push("", describeFinding(index, finding, uncommitted, choices.around, level));
  };
  if (!choices.byFile) {
    for (const finding of findings) add(finding, "###");
    return out;
  }
  for (const [path, its] of byFile(findings)) {
    out.push("", path === null ? "### About all of it" : `### In ${inline(path)}`);
    for (const finding of its) add(finding, "####");
  }
  return out;
}

function suggestedName(request) {
  const repository = request.repository;
  const base =
    repository.kind === "pull-request"
      ? `${slug(repository.repository)}${repository.number != null ? `-pr${Number(repository.number)}` : ""}`
      : slug(repository.name);
  const head = slug(request.revisions.head.id).slice(0, 12);
  return `handoff-${base}-${head}.md`;
}

function format(choices, request, contract, document) {
  if (contract !== CONTRACT) {
    throw new Error(`unsupported handoff contract ${contract}`);
  }
  const data = JSON.parse(document);
  if (data.schema !== REQUEST_SCHEMA) {
    throw new Error(`unsupported handoff request ${data.schema}`);
  }
  if (data.request !== request) {
    throw new Error(`the request document is for ${data.request}, not ${request}`);
  }
  const revisions = describeRevisions(data.revisions);
  const uncommitted = isUncommitted(data.revisions);
  const outcome = clean(data.outcome ?? "").trim();
  const findings = data.findings;
  const out = [
    "# Code review handoff",
    "",
    "This is a self-contained task prepared from a code review. The reviewer chose the " +
      "observations below for you to act on. Preparing this document did not send, start or " +
      "assign anything: it reaches you only because someone gave it to you.",
    "",
    "## Repository",
    "",
    ...describeRepository(data.repository),
    "",
    "## Revisions",
    "",
    ...revisions.lines,
    "",
    revisions.command,
    "",
    ...(choices.commits && !uncommitted ? [...describeCommits(data.commits), ""] : []),
    "## Requested outcome",
    "",
    outcome === ""
      ? "No outcome was requested: these are observations, not instructions."
      : quote(outcome),
    "",
    `## Observations (${plural(findings.length, "observation", "observations")})`,
  ];
  out.push(...describeFindings(findings, uncommitted, choices));
  return {
    schema: DOCUMENT_SCHEMA,
    request,
    media_type: MEDIA_TYPE,
    file_name: suggestedName(data),
    text: `${out.join("\n")}\n`,
  };
}

export default class MarkdownHandoff extends View {
  init(_props, _cx) {
    declare_headless();
    this.token = register_handoff_format(FORMAT, FORMAT_TITLE, MEDIA_TYPE, {
      commits: "include_commits",
    });
    const settings = claim_settings();
    this.format = (request, contract, document) =>
      format(
        {
          byFile: read_setting(settings, "group_by") === "file",
          around: read_setting(settings, "quoted_lines"),
          commits: read_setting(settings, "include_commits"),
        },
        request,
        contract,
        document,
      );
  }

  render(_cx) {
    return div().child(new HandoffFormatter(FORMAT, this.token, this.format));
  }
}
