// Contract: docs/plugins/analyzers.md. Run it: docs/plugins/README.md, "Run an example".
//
// The example background analyzer: a small, runnable plugin that uses the
// public analyzer contract, and the fixture the integration tests load.
//
// An analyzer reads one comparison and answers with findings and coverage
// marks. The reviewer starts a run ("Run Example analyzer", Ctrl+Alt+A); it
// proceeds in the background while they keep reading. Everything it adds is the
// reviewer's private draft, attributed to this plugin and this run, selected for
// nothing, and every mark it makes is named in the file list and the total.
//
// The contract (documented in full on the host's `analyzer` module):
//
//   The host calls `analyze(request, contract, document)`:
//     request   the generation of the run, echoed in the answer;
//     contract  the contract version (1);
//     document  one JSON text, `proofread.analyzer-request/1`: the run's
//               number, the review and its pinned revisions, and the
//               comparison's files, each side with the text the workspace has
//               loaded. A side it has NOT loaded (`not-loaded`), a binary side
//               (`binary`) and one over the size bounds (`omitted`) carry no
//               text; this analyzer says nothing about them.
//   It answers `null` while it is not ready (the host asks again whenever this
//   view renders, so call `cx.notify()` when you are), or one object,
//   `proofread.analyzer-result/1`:
//     { schema, request, findings: [...], coverage: [...] }
//   A finding is { key, text, scope: "comparison" | "file" | "line", file,
//   side, line }. The `key` is yours and must stay the same for the same
//   observation: a rerun that offers a key the review already holds changes
//   nothing. A coverage entry is { file }.
//   The host refuses a whole result that breaks the contract and an item that
//   does, and shows the reviewer which. It never takes more than 100 findings or
//   1000 coverage entries, more than 8000 characters in a finding, or a line
//   that is not a real line of that side of that file.
//
// What an analyzer cannot do is part of the contract: there is no operation to
// select a finding for GitHub or an agent handoff, to choose a verdict, to
// submit, reply or export, or to touch a finding or mark that is not yours. This
// plugin has no network, forge or account access.
//
// What this analyzer does: every added or changed line of a loaded file that
// says `TODO` becomes a line finding; a file that says `FIXME` anywhere becomes
// a file finding; the run's totals become one comparison finding; and every
// loaded file with neither marker is marked covered.
//
// Controls for trying (and testing) the contract:
//   * MODE changes what the analyzer does. `normal` is described above;
//     `throw` fails; `schema` answers with the wrong schema; `items` mixes
//     good items with ones the host refuses item by item (including
//     withdrawals of keys it never contributed); `evolve` demonstrates update
//     and withdraw across runs: it remembers how many times it has answered
//     (a real plugin keeps its own memory) and on round 1 contributes
//     `evolve:note` (its words say the round) and `evolve:temp`; on round 2 it
//     UPDATES `evolve:note` and WITHDRAWS `evolve:temp`; on round 3 it
//     contributes `evolve:temp` again; `meddle` offers a withdrawal of keys
//     another plugin contributed and keys nobody did, which the host refuses.
//   * Clicking anywhere in this plugin's view toggles "hold answers": while it
//     is held the analyzer answers `null`, so a run stays pending, until you
//     click again. A real analyzer would be waiting for its own work (a
//     process, a request); a click is the same thing a plugin can do to be
//     late, on purpose, by itself.
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { AnalyzerRunner } from "proofread-native";
import { register_analyzer } from "proofread";

const ANALYZER = "example-analyzer";
const TITLE = "Example analyzer";
const MODE = "normal";

const REQUEST_SCHEMA = "proofread.analyzer-request/1";
const RESULT_SCHEMA = "proofread.analyzer-result/1";
const CONTRACT = 1;

function plural(count, one, many) {
  return count === 1 ? `1 ${one}` : `${count} ${many}`;
}

// The lines of a side's loaded text, or null when the host did not give any.
function linesOf(side) {
  return side && side.content === "text" ? side.text.split("\n") : null;
}

function normal(generation, request) {
  const findings = [];
  const coverage = [];
  let read = 0;
  let todos = 0;
  for (const file of request.files) {
    const modified = linesOf(file.modified);
    if (modified === null) continue;
    read += 1;
    // A line of the modified side is "changed" when the original side does not
    // have it. The host does not number the diff for us; this is enough here.
    const before = new Set(linesOf(file.original) ?? []);
    let noted = false;
    modified.forEach((text, index) => {
      if (text.includes("TODO") && !before.has(text)) {
        todos += 1;
        noted = true;
        findings.push({
          key: `todo:${file.file}:${text.trim()}`,
          text: `A TODO was added: ${text.trim()}`,
          scope: "line",
          file: file.file,
          side: "modified",
          line: index + 1,
        });
      }
    });
    if (modified.some((text) => text.includes("FIXME"))) {
      noted = true;
      findings.push({
        key: `fixme:${file.file}`,
        text: `${file.path} still has a FIXME.`,
        scope: "file",
        file: file.file,
      });
    }
    if (!noted) coverage.push({ file: file.file });
  }
  findings.push({
    key: "summary",
    text: `Read ${plural(read, "file", "files")}: ${plural(todos, "added TODO", "added TODOs")}.`,
    scope: "comparison",
  });
  return { schema: RESULT_SCHEMA, request: generation, findings, coverage };
}

// A result with good items among ones the host refuses item by item.
function items(generation, request) {
  const first = request.files[0];
  return {
    schema: RESULT_SCHEMA,
    request: generation,
    findings: [
      { key: "good", text: "A good one.", scope: "comparison" },
      { key: "nowhere", text: "No such file.", scope: "file", file: "no/such/file" },
      {
        key: "far",
        text: "No such line.",
        scope: "line",
        file: first.file,
        side: "modified",
        line: 100000,
      },
      { key: "good", text: "Same key again.", scope: "comparison" },
    ],
    withdraw: [7, "", "never-contributed"],
    coverage: [{ file: first.file }, { file: "no/such/file" }],
  };
}

// What this analyzer has answered in this load; a real plugin keeps its own
// memory of what it said before in just this way.
let round = 0;

// Update and withdraw across runs.
function evolve(generation, request) {
  round += 1;
  const findings = [
    {
      key: "evolve:note",
      text: `Round ${round}: the analyzer's current view.`,
      scope: "comparison",
    },
  ];
  const withdraw = [];
  if (round === 1 || round >= 3) {
    findings.push({
      key: "evolve:temp",
      text: `Temporary note, round ${round}.`,
      scope: "file",
      file: request.files[0].file,
    });
  }
  if (round === 2) withdraw.push("evolve:temp");
  return { schema: RESULT_SCHEMA, request: generation, findings, withdraw, coverage: [] };
}

// Withdrawals the host refuses: keys this analyzer never contributed.
function meddle(generation) {
  return {
    schema: RESULT_SCHEMA,
    request: generation,
    findings: [],
    withdraw: ["evolve:temp", "evolve:note", "nothing-like-it"],
    coverage: [],
  };
}

function analyze(generation, contract, document, hold) {
  if (contract !== CONTRACT) {
    throw new Error(`unsupported analyzer contract ${contract}`);
  }
  const request = JSON.parse(document);
  if (request.schema !== REQUEST_SCHEMA) {
    throw new Error(`unexpected request schema ${request.schema}`);
  }
  if (hold) return null;
  switch (MODE) {
    case "throw":
      throw new Error("the example analyzer was told to fail");
    case "schema":
      return { schema: "proofread.analyzer-result/9", request: generation };
    case "items":
      return items(generation, request);
    case "evolve":
      return evolve(generation, request);
    case "meddle":
      return meddle(generation);
    default:
      return normal(generation, request);
  }
}

export default class ExampleAnalyzer extends View {
  init(_props, _cx) {
    // Declares this load's analyzer and keeps the load token the host-issued
    // analyzer surface requires.
    this.token = register_analyzer(ANALYZER, TITLE);
    this.hold = false;
    this.analyze = (generation, contract, document) =>
      analyze(generation, contract, document, this.hold);
  }

  render(cx) {
    const colors = cx.theme().colors;
    return v_flex()
      .id("example-analyzer-view")
      .size_full()
      .p_2()
      .gap_1()
      .bg(colors.background)
      .text_color(colors.foreground)
      // The whole view is the control: a click anywhere toggles the hold.
      .on_click((_event, cx) => {
        this.hold = !this.hold;
        cx.notify();
      })
      .child(
        h_flex()
          .gap_2()
          .items_center()
          .child(div().text_sm().child(`${TITLE} · ${MODE}`))
          .child(
            div()
              .px_2()
              .py_1()
              .border_1()
              .border_color(colors.border)
              .text_xs()
              .child(this.hold ? "Answers held: click to answer" : "Click to hold answers"),
          ),
      )
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(new AnalyzerRunner(ANALYZER, this.token, this.analyze)),
      );
  }
}
