// The example background analyzer: a small, runnable plugin that uses the
// public analyzer contract, and the fixture the integration tests load.
//
// Controls for trying (and testing) the contract:
//   * MODE changes what the analyzer does. `throw` fails; `schema` answers
//     with the wrong schema; `items` mixes good items with ones the host
//     refuses item by item (including withdrawals of keys it never
//     contributed); `evolve` demonstrates update and withdraw across runs;
//     `meddle` offers a withdrawal of keys another plugin contributed and keys
//     nobody did, which the host refuses.
//   * Clicking anywhere in this plugin's view toggles "hold answers": while it
//     is held the analyzer answers `null`, so a run stays pending, until you
//     click again.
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

let round = 0;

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
