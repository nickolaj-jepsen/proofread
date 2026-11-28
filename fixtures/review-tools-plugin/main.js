// The example review tools: a small, runnable plugin that uses two public
// contracts, and the package the integration tests load.
//
//   * FILE FILTERS (`proofread.file-filter/1`): "Tests only" and "Docs only"
//     narrow the changed-file list of a branch review. They are offered in the
//     file list's own header, always together with the name of this plugin, and
//     "All files" is always first.
//   * FINDING ACTIONS (`proofread.finding-action/1`): "Mark as nit" and "Copy as
//     TODO" are offered on a private finding's card and in the draft, by name
//     and with this plugin's name.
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
// Controls for trying (and testing) the contracts
// ---------------------------------------------------------------------------
//   * FILTER_MODE changes what the filters do. `normal` is described above;
//     `throw` fails; `schema` answers with the wrong schema; `unknown` also
//     keeps a file that was never sent; `empty` keeps nothing.
//   * HOLD makes the answers late on purpose, as a plugin waiting for its own
//     work would be: the view draws a control, and while the answers are held
//     the filters answer `null`. Clicking it releases them, delivering the
//     answer to the FIRST question it was held on, even if the review has moved
//     on since, which the host must then drop as stale.
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { FileFilter } from "proofread-native";
import { declare_headless, register_file_filter } from "proofread";

const FILTER_MODE = "normal";
const HOLD = false;

const FILTER_RESULT_SCHEMA = "proofread.file-filter-result/1";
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
    this.answers = FILTERS.map((filter) => (generation, contract, document) => {
      const answer = filterAnswer(filter, generation, contract, document);
      if (this.held) {
        if (!this.stuck.has(filter.id)) this.stuck.set(filter.id, answer);
        return null;
      }
      const late = this.stuck.get(filter.id);
      if (late) {
        this.stuck.delete(filter.id);
        return late;
      }
      return answer;
    });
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
      .children(
        FILTERS.map((filter, index) =>
          new FileFilter(filter.id, this.token, this.answers[index]),
        ),
      );
  }
}
