// A separately supplied fixture plugin that contributes ONLY a grouping
// provider: no forge provider and no comparison tool.
import { View, div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { GroupingSurface } from "proofread-native";
import { register_grouping_provider } from "proofread";

const SCHEMA = "proofread.review-groups/1";
const CONTRACT = 1;

// Change this to see a different grouping with unchanged review data and the
// same host binary: the outline is computed here.
const REVISION = "revision 1";

const TOPICS = [
  {
    id: "composition",
    title: "Application composition",
    explanation:
      "The window bootstrap and the module that composes it arrive together.",
    keep: (path) => path === "crates/proofread/src/lib.rs",
  },
  {
    id: "layout",
    title: "Workspace layout",
    explanation:
      "The split workspace, the view that renders its panes, and the note that\
      describes the layout.",
    keep: (path) =>
      path === "crates/proofread/src/view.rs" || path === "docs/layout.md",
  },
  {
    id: "documentation",
    title: "Sample documentation",
    explanation:
      "What the bundled sample promises, and when those words changed.",
    keep: (path) => path.startsWith("docs/"),
  },
  {
    id: "record",
    title: "Review record",
    explanation:
      "The structured record a specialized comparison tool parses.",
    keep: (path) => path === "fixtures/review.record",
  },
];

function buildGroups(request, contract, source, comparisons) {
  if (contract !== CONTRACT) {
    throw new Error(`unsupported review-group contract ${contract}`);
  }
  const groups = [];
  for (const topic of TOPICS) {
    const references = [];
    for (const [id, original, modified, files] of comparisons) {
      const selected = files
        .filter(([, path]) => topic.keep(path))
        .map(([fileId]) => fileId);
      if (selected.length === 0) continue;
      references.push({
        comparison: id,
        original,
        modified,
        files: selected,
      });
    }
    if (references.length === 0) continue;
    groups.push({
      id: topic.id,
      title: topic.title,
      explanation: `${topic.explanation} Reviewed ${source}: ${comparisons.length} comparisons, ${REVISION}.`,
      references,
    });
  }
  return { schema: SCHEMA, request, groups };
}

export default class FixtureGrouping extends View {
  init(_props, _cx) {
    this.token = register_grouping_provider(
      "review-groups",
      "Fixture review groups",
    );
    this.compute = buildGroups;
  }

  render(cx) {
    const colors = cx.theme().colors;
    return v_flex()
      .size_full()
      .p_2()
      .gap_1()
      .bg(colors.background)
      .text_color(colors.foreground)
      .child(
        div()
          .text_sm()
          .text_color(colors.muted_foreground)
          .child(`Fixture grouping · ${REVISION}`),
      )
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(new GroupingSurface("review-groups", this.token, this.compute)),
      );
  }
}
