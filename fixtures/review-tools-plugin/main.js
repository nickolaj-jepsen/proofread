// Contract: docs/plugins/file-filters.md and docs/plugins/finding-actions.md. Run it: docs/plugins/README.md, "Run an example".
//
// The example review tools: a small, runnable plugin that uses two public
// contracts, and the package the integration tests load.
//
//   * FILE FILTERS (`proofread.file-filter-request/1`, `proofread.file-filter-result/1`): "Tests only" and "Docs only"
//     narrow the changed-file list of a branch review. They are offered in the
//     file list's own header, always together with the name of this plugin, and
//     "All files" is always first.
//   * FINDING ACTIONS (`proofread.finding-action-request/1`, `proofread.finding-action-result/1`): "Mark as nit" and "Copy as
//     TODO" are offered in the menu of a private finding's card, by name
//     and with this plugin's name, and in the finding-action chooser (the
//     palette's "Run a plugin's action on a finding…").
//
// The workspace draws the list, the card, the control and the editor. This
// plugin only answers questions with plain data, and the host checks every
// answer against the question it asked before it uses any of it.
//
// ---------------------------------------------------------------------------
// FILE FILTERS
// ---------------------------------------------------------------------------
// Declared with `register_file_filter(id, title)` (id: lowercase letters, digits
// `.` `-` `_`; title: at most 40 characters). Each filter is answered through the
// host's `FileFilter` element, which calls the function you give it with
// `(request, contract, document)`:
//
//     request   the generation of the question, which the answer must echo;
//     contract  the contract version (1);
//     document  one JSON text, `proofread.file-filter-request/1`:
//               { schema, request, filter: { id, title }, comparison,
//                 files: [ { file, path, old_path, status } ] }
//               `status` is added, deleted, modified, renamed or mode-changed.
//               It carries the changed files of the comparison on screen and
//               nothing else: no content, no findings, no coverage, no draft.
//
// Answer one object, `proofread.file-filter-result/1`:
//
//     { schema, request, keep: [ <file id>, ... ] }
//
// `keep` names the files the list shows, by the `file` ids you were given. The
// host refuses an answer that names a file it did not send, names one twice,
// has another field, or is for an older request, and then shows all files and
// says why. Answer `null` while you are not ready; the host asks again when this
// view renders. A filter chooses what is listed: it cannot select, hide from
// the review, mark or send a file, and the review's coverage still counts every
// file.
//
// ---------------------------------------------------------------------------
// FINDING ACTIONS
// ---------------------------------------------------------------------------
// Declared with `register_finding_action(id, title)` (same rules as a filter).
// Each action is answered through the host's `FindingActionHandler` element,
// which calls the function you give it with `(request, contract, document)`:
//
//     document  one JSON text, `proofread.finding-action-request/1`:
//               { schema, request, action: { id, title },
//                 review: { repository, revisions },
//                 finding: { text, scope, path, old_path, side, line, snippet,
//                            standing, written_against, origin,
//                            edited_by_reviewer } }
//               It is about ONE finding the reviewer invoked the action on,
//               and the review's identity and pinned revisions: not the rest of
//               the draft, not selections, coverage or publications.
//               `scope` is "comparison", "file" or "line"; `path`, `side`,
//               `line` and `snippet` are there for the scopes that have them;
//               `origin` says which plugin's run wrote the finding, if one did.
//
// Answer one object, `proofread.finding-action-result/1`:
//
//     { schema, request, effect, text }
//
// `effect` is one of exactly two, and the host applies it itself:
//
//     "suggest-text"  the finding's own editor opens with `text` (at most 8000
//                     characters) for the reviewer to save or cancel. Nothing
//                     changes until they save; saving is an ordinary edit of
//                     their own finding (an analyzer's finding becomes "edited
//                     by you", and copies already sent or exported stay as
//                     they were).
//     "copy-text"     `text` (at most 16 KiB) goes on the clipboard, and a
//                     notice names this action and this plugin.
//
// There is no effect that selects or deselects a finding for GitHub or a
// handoff, chooses a verdict, submits, replies, exports, saves a file, marks
// coverage, updates the review or creates or removes a finding. Anything else
// as `effect` is refused, and nothing changes. An answer for a finding that
// changed or was removed since the reviewer pressed the button is dropped.
//
// ---------------------------------------------------------------------------
// Controls for trying (and testing) the contracts
// ---------------------------------------------------------------------------
//   * FILTER_MODE changes what the filters do. `normal` is described above;
//     `throw` fails; `schema` answers with the wrong schema; `unknown` also
//     keeps a file that was never sent; `empty` keeps nothing; `action`
//     answers with a finding-action result, which the host must refuse.
//   * ACTION_MODE changes what the actions do. `normal` is described above;
//     `throw` fails; `select` answers with an effect that does not exist
//     ("select-for-github"), which the host must refuse; `schema` answers
//     with a file-filter result, which the host must refuse.
//   * HOLD makes the answers late on purpose, as a plugin waiting for its own
//     work would be: the view draws a control, and while the answers are held
//     the filters answer `null`. Clicking it releases them, delivering the
//     answer to the FIRST question it was held on, even if the review has moved
//     on since, which the host must then drop as stale.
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

// Each filter says which of the supplied files it keeps.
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
    // A finding-action-shaped answer, which the host must refuse.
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

// Each action says what it answers for the one finding it was asked about.
const ACTIONS = [
  {
    id: "mark-as-nit",
    title: "Mark as nit",
    // Suggests the finding's own words prefixed with "nit: ".
    answer: (finding) => ({
      effect: "suggest-text",
      text: finding.text.startsWith("nit: ") ? finding.text : `nit: ${finding.text}`,
    }),
  },
  {
    id: "copy-as-todo",
    title: "Copy as TODO",
    // Copies a one-line TODO naming the finding's place.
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
    // A file-filter-shaped answer, which the host must refuse.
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
    // Declares this load's filters and keeps the load token the host-issued
    // elements require. Nothing is drawn unless the answers are held.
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
    // While held, an answer is kept and `null` is returned; released, the first
    // answer that was kept is delivered, however old, and then the live ones.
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
