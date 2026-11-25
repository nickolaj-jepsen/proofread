// A separately supplied fixture plugin: its script, not Proofread's binary,
// declares the comparison tool and computes the comparison. Change the
// revision below, load it again with the same host binary, and the same
// comparison gets a different plugin-produced result.
//
// The plugin computes over both supplied artifact versions. It never reads a
// repository, the network, or a subprocess: the host passes the original and
// modified contents to the computation callback, and the host validates the
// plain-data result before drawing it.
import { View, div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { ComparisonSurface } from "proofread-comparison";
import { register_comparison_tool } from "proofread";

// Change this to see a different result for unchanged input with the same
// host binary: the summary is computed here, not by the host.
const REVISION = "revision 1";

// FNV-1a over the supplied text, in UTF-16 code units so the host's own
// oracle and this script agree for any content.
function digest(text) {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function compare(generation, comparison, originalSnapshot, modifiedSnapshot, path, original, modified) {
  const before = original.split("\n");
  const after = modified.split("\n");
  const rows = [];
  let changed = 0;
  for (let index = 0; index < Math.max(before.length, after.length); index += 1) {
    const was = before[index] ?? "";
    const is = after[index] ?? "";
    if (was === is) continue;
    changed += 1;
    if (rows.length < 32) {
      const text = `${index + 1}: ${was} → ${is}`;
      rows.push({ text: text.slice(0, 200), changed: true });
    }
  }
  return {
    schema: "proofread.comparison-result/1",
    request: generation,
    summary: `${path}: ${REVISION} · ${changed} changed lines · ${comparison}`,
    original_digest: digest(original),
    modified_digest: digest(modified),
    rows,
  };
}

export default class FixtureComparison extends View {
  init(_props, _cx) {
    // Declares the contribution for this load and gets the load token the
    // host-issued comparison surface requires.
    this.token = register_comparison_tool("artifact-diff", "Fixture artifact comparison");
    this.compute = compare;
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
          .child(`Fixture artifact comparison · ${REVISION}`),
      )
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(new ComparisonSurface("artifact-diff", this.token, this.compute)),
      );
  }
}
