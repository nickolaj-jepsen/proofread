// A separately supplied fixture plugin that contributes ONLY a comparison tool:
// no forge provider and no grouping provider.
import { View, div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { ComparisonSurface } from "proofread-native";
import { register_comparison_tool } from "proofread";

const REVISION = "revision 1";
const CONTRIBUTION = "size-view";
const MEDIA = "application/vnd.proofread.review-record";
const CONTRACT = 2;

function byteLength(text) {
  let padding = 0;
  if (text.endsWith("==")) padding = 2;
  else if (text.endsWith("=")) padding = 1;
  return (text.length / 4) * 3 - padding;
}

// FNV-1a over the encoded text.
function digest(text) {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function measure(
  generation,
  contract,
  _comparison,
  _originalSnapshot,
  _modifiedSnapshot,
  path,
  _originalMedia,
  _originalSchema,
  _originalEncoding,
  originalBytes,
  _modifiedMedia,
  _modifiedSchema,
  _modifiedEncoding,
  modifiedBytes,
) {
  if (contract !== CONTRACT) {
    throw new Error(`unsupported comparison contract ${contract}`);
  }
  const before = byteLength(originalBytes);
  const after = byteLength(modifiedBytes);
  return {
    schema: "proofread.comparison-result/1",
    request: generation,
    summary: `${path}: viewer ${REVISION} · ${before} bytes → ${after} bytes`,
    original_digest: digest(originalBytes),
    modified_digest: digest(modifiedBytes),
    rows: [{ text: `size: ${before} → ${after}`, changed: before !== after }],
  };
}

export default class FixtureViewer extends View {
  init(_props, _cx) {
    this.token = register_comparison_tool(CONTRIBUTION, "Fixture size viewer", MEDIA);
    this.compute = measure;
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
          .flex_1()
          .min_h_0()
          .child(new ComparisonSurface(CONTRIBUTION, this.token, this.compute)),
      );
  }
}
