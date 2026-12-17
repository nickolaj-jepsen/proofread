// The example review tools: a small, runnable plugin that uses two public
// contracts, and the package the integration tests load.
//
// Controls for trying (and testing) the contracts:
//   * FILTER_MODE changes what the filters do. `throw` fails; `schema` answers
//     with the wrong schema; `unknown` also keeps a file that was never sent;
//     `empty` keeps nothing; `action` answers with a finding-action result,
//     which the host must refuse.
//   * ACTION_MODE changes what the actions do. `throw` fails; `select` answers
//     with an effect that does not exist ("select-for-github"), which the host
//     must refuse; `schema` answers with a file-filter result, which the host
//     must refuse.
//   * HOLD makes the answers late on purpose: the view draws a control, and
//     while the answers are held the filters answer `null`. Clicking it
//     releases them, delivering the answer to the FIRST question it was held
//     on, even if the review has moved on since, which the host must then drop
//     as stale.
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { FileFilter, FindingActionHandler } from "proofread-native";
import {
  declare_headless,
  register_file_filter,
  register_finding_action,
} from "proofread";

const FILTER_MODE = "normal";
const ACTION_MODE = "normal";
const HOLD = false;

const FILTER_RESULT_SCHEMA = "proofread.file-filter-result/1";
const ACTION_RESULT_SCHEMA = "proofread.finding-action-result/1";
const CONTRACT = 1;

const FILTERS = [
  {
    id: "tests-only",
    title: "Tests only",
    keep: (file) =>
      /(^|\/)(tests?|__tests__)\//.test(file.path) ||
      /(_test|\.test|\.spec)\.[a-z]+$/.test(file.path),
  },
  {
    id: "docs-only",
    title: "Docs only",
    keep: (file) => file.path.endsWith(".md") || file.path.startsWith("docs/"),
  },
];

function filterAnswer(filter, generation, contract, document) {
  if (contract !== CONTRACT) {
    throw new Error(`unsupported file-filter contract ${contract}`);
  }
  if (FILTER_MODE === "throw") throw new Error("the filter broke");
  const request = JSON.parse(document);
  if (FILTER_MODE === "action") {
    return {
      schema: ACTION_RESULT_SCHEMA,
      request: generation,
      effect: "copy-text",
      text: "not a file filter's answer",
    };
  }
  let keep = FILTER_MODE === "empty"
    ? []
    : request.files.filter(filter.keep).map((file) => file.file);
  if (FILTER_MODE === "unknown") keep = [...keep, "no/such/file"];
  return {
    schema:
      FILTER_MODE === "schema" ? "proofread.file-filter-result/2" : FILTER_RESULT_SCHEMA,
    request: generation,
    keep,
  };
}

const ACTIONS = [
  {
    id: "mark-as-nit",
    title: "Mark as nit",
    answer: (finding) => ({
      effect: "suggest-text",
      text: finding.text.startsWith("nit: ") ? finding.text : `nit: ${finding.text}`,
    }),
  },
  {
    id: "copy-as-todo",
    title: "Copy as TODO",
    answer: (finding) => {
      const where =
        finding.scope === "line"
          ? `${finding.path}:${finding.line}`
          : finding.scope === "file"
            ? finding.path
            : "the whole review";
      return {
        effect: "copy-text",
        text: `TODO(${where}): ${finding.text.split("\n")[0]}`,
      };
    },
  },
];

function actionAnswer(action, generation, contract, document) {
  if (contract !== CONTRACT) {
    throw new Error(`unsupported finding-action contract ${contract}`);
  }
  if (ACTION_MODE === "throw") throw new Error("the action broke");
  const request = JSON.parse(document);
  if (ACTION_MODE === "schema") {
    return {
      schema: FILTER_RESULT_SCHEMA,
      request: generation,
      keep: [],
    };
  }
  const answer =
    ACTION_MODE === "select"
      ? { effect: "select-for-github", text: request.finding.text }
      : action.answer(request.finding);
  return { schema: ACTION_RESULT_SCHEMA, request: generation, ...answer };
}

export default class ExampleReviewTools extends View {
  init(_props, _cx) {
    if (!HOLD) declare_headless();
    this.held = HOLD;
    this.stuck = new Map();
    this.token = null;
    for (const filter of FILTERS) {
      this.token = register_file_filter(filter.id, filter.title);
    }
    for (const action of ACTIONS) {
      this.token = register_finding_action(action.id, action.title);
    }
    const delivered = (name, make) => (generation, contract, document) => {
      const answer = make(generation, contract, document);
      if (this.held) {
        if (!this.stuck.has(name)) this.stuck.set(name, answer);
        return null;
      }
      const late = this.stuck.get(name);
      if (late) {
        this.stuck.delete(name);
        return late;
      }
      return answer;
    };
    this.answers = FILTERS.map((filter) =>
      delivered(`filter:${filter.id}`, (generation, contract, document) =>
        filterAnswer(filter, generation, contract, document),
      ),
    );
    this.actionAnswers = ACTIONS.map((action) =>
      delivered(`action:${action.id}`, (generation, contract, document) =>
        actionAnswer(action, generation, contract, document),
      ),
    );
  }

  render(cx) {
    const colors = cx.theme().colors;
    return v_flex()
      .id("example-review-tools-view")
      .size_full()
      .p_2()
      .gap_1()
      .bg(colors.background)
      .text_color(colors.foreground)
      .on_click((_event, cx) => {
        this.held = false;
        cx.notify();
      })
      .child(
        h_flex()
          .gap_2()
          .items_center()
          .child(div().text_sm().child("Example review tools"))
          .child(
            div()
              .px_2()
              .py_1()
              .border_1()
              .border_color(colors.border)
              .text_xs()
              .child(this.held ? "Answers held: click to answer" : "Answering"),
          ),
      )
      .children([
        ...FILTERS.map((filter, index) =>
          new FileFilter(filter.id, this.token, this.answers[index]),
        ),
        ...ACTIONS.map((action, index) =>
          new FindingActionHandler(action.id, this.token, this.actionAnswers[index]),
        ),
      ]);
  }
}
