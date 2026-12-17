// Contract: docs/plugins/handoff-formats.md. Run it: docs/plugins/README.md, "Run an example".
//
// Proofread's bundled Markdown handoff formatter.
//
// This is an ordinary handoff-format plugin: it uses the same contract any
// other formatter would, declared through `register_handoff_format` and
// answered through the native `HandoffFormatter` element. Nothing here is known
// to the host by name, and it is a package of its own, separate from the GitHub
// provider and from any viewer.
//
// The contract (documented in full on the host's `handoff` module):
//
//   The host calls `format(request, contract, document)`:
//     request   the generation of the request, echoed in the answer;
//     contract  the contract version (1);
//     document  one JSON text, `proofread.handoff-request/1`: the review's
//               identity, the exact revisions, the reviewer's requested
//               outcome, and ONLY the findings the reviewer selected, each with
//               its words, its scope (comparison, file or line), its path, line
//               and side, the lines around it, and where it stands in the
//               current revisions.
//   It answers one object, `proofread.handoff-document/1`:
//     { schema, request, media_type: "text/markdown", file_name, text }
//   The host refuses a document over 512 KiB, with a control character other
//   than newline or tab, with a file name that has a path separator, or with
//   another media type than this plugin declared. It drops an answer whose
//   `request` is not the current one.
//
// This plugin has no network, forge or account access. It is never given
// unselected findings, the GitHub selection or summary, coverage, or the
// publication history, and it holds no state: the same request always gives the
// same text, so what the reviewer previews is what is copied and saved.
//
// What the document does with the reviewer's words and with other people's:
//   * A finding's text is the reviewer's own and may itself be Markdown. Every
//     line of it is quoted with `> `, so a heading, a rule or an unbalanced code
//     fence inside it stays inside its own quotation and cannot change the
//     structure for the observations after it. The text is not altered.
//   * Paths, titles, branch names and addresses are one-line facts: each is a
//     code span whose backtick delimiter is longer than any run of backticks in
//     the value, with its line breaks turned into spaces.
//   * A snippet is a fenced block whose fence is longer than any run of
//     backticks in the snippet, so a file that contains a fence cannot close it.
//   * Control characters other than newline and tab are shown as U+FFFD, and
//     line endings are normalised to newlines.
//   * Nothing is sent, started or assigned by this document, and it says so.
import { View, div } from "gpui-kit";
import { HandoffFormatter } from "proofread-native";
import { declare_headless, register_handoff_format } from "proofread";

const FORMAT = "markdown";
const FORMAT_TITLE = "Markdown";
const MEDIA_TYPE = "text/markdown";
const REQUEST_SCHEMA = "proofread.handoff-request/1";
const DOCUMENT_SCHEMA = "proofread.handoff-document/1";
const CONTRACT = 1;

// Line endings become newlines, and a control character that is not a newline
// or a tab is shown as the replacement character.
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

// The longest run of backticks in `text`.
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
  // A finding whose line was not found is quoted as it was on the earlier
  // revisions, so its side is not the base or head described above.
  if (finding && finding.standing === "unmatched") {
    return side === "original"
      ? "the original side of the earlier revisions"
      : "the modified side of the earlier revisions";
  }
  return side === "original"
    ? "the original side (the base of the comparison)"
    : "the modified side (the head of the comparison)";
}

function heading(index, finding) {
  // One thing is said about a place: where it is in the revisions described
  // above, or, when it was not found there, that it is where it was written.
  const earlier = finding.standing === "unmatched" ? ", as written on earlier revisions" : "";
  if (finding.scope === "comparison") return `### ${index}. The whole comparison`;
  if (finding.scope === "file") return `### ${index}. File ${inline(finding.path)}${earlier}`;
  return (
    `### ${index}. Line ${Number(finding.line)} of ${inline(finding.path)}, ` +
    (finding.side === "original" ? "original side" : "modified side") +
    earlier
  );
}

function snippetBlock(finding) {
  const snippet = finding.snippet;
  const last = snippet.first_line + snippet.lines.length - 1;
  const width = String(last).length;
  const lines = snippet.lines.map((text, at) => {
    const number = String(snippet.first_line + at).padStart(width, " ");
    const mark = at === snippet.focus ? ">" : " ";
    return `${mark} ${number} | ${clean(text).replace(/\n/g, " ")}`.replace(/\s+$/, "");
  });
  const shown =
    snippet.lines.length === 1
      ? `Line ${snippet.first_line}`
      : `Lines ${snippet.first_line} to ${last}`;
  return [
    `${shown} of ${inline(finding.path)} on ${sideWords(finding.side, finding)}; ` +
      `\`>\` marks line ${Number(finding.line)}:`,
    "",
    block(lines, "text"),
  ].join("\n");
}

function describeFinding(index, finding, uncommitted) {
  const parts = [heading(index, finding), "", quote(finding.text)];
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
      `This was ${earlierWords ?? "written before the review was updated"}; the line was found ` +
        `again in the revisions described above, at line ${Number(finding.line)} ` +
        `(it was line ${Number(finding.moved_from)}).`,
    );
  } else if (finding.standing === "unmatched") {
    notes.push(
      `This was ${earlierWords ?? "written before the review was updated"} and its ` +
        `${finding.scope === "line" ? "line" : "place"} was not found in the revisions ` +
        `described above. ${clean(finding.reason ?? "")} ` +
        (finding.scope === "line"
          ? "What follows is the line as it was when this was written; its number and side " +
            "belong to the earlier revisions."
          : "The place named is the one it was written on."),
    );
  } else if (earlierWords) {
    notes.push(
      `This was ${earlierWords} and still applies to the revisions described above.`,
    );
  }
  if (notes.length > 0) parts.push("", notes.join("\n\n"));
  if (finding.scope === "line") parts.push("", snippetBlock(finding));
  return parts.join("\n");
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

function format(request, contract, document) {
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
    "## Requested outcome",
    "",
    outcome === ""
      ? "No outcome was requested: these are observations, not instructions."
      : quote(outcome),
    "",
    `## Observations (${plural(findings.length, "observation", "observations")})`,
  ];
  findings.forEach((finding, at) => {
    out.push("", describeFinding(at + 1, finding, isUncommitted(data.revisions)));
  });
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
    // This plugin draws nothing of its own: it only answers the host.
    declare_headless();
    this.token = register_handoff_format(FORMAT, FORMAT_TITLE, MEDIA_TYPE);
    this.format = format;
  }

  render(_cx) {
    return div().child(new HandoffFormatter(FORMAT, this.token, this.format));
  }
}
