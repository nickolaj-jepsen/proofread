// Contract: docs/plugins/comparison-tools.md. Run it: docs/plugins/README.md, "Run an example".
//
// A separately supplied fixture plugin that contributes ONLY a comparison tool:
// no forge provider and no grouping provider. It exists so a review can run it
// side by side with a different package (the grouping fixture) and show that
// each contribution works without the other.
//
// It presents the structured review record by reporting how large each side
// is. The host hands over both sides as canonical base64 text; the sizes and
// digests below are computed here, never by the host.
import { View, div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { ComparisonSurface } from "proofread-native";
import { register_comparison_tool } from "proofread";

const REVISION = "revision 1";
const CONTRIBUTION = "size-view";
const MEDIA = "application/vnd.proofread.review-record";
const CONTRACT = 2;

// The byte length a canonical, padded base64 string encodes.
function byteLength(text) {
  let padding = 0;
  if (text.endsWith("==")) padding = 2;
  else if (text.endsWith("=")) padding = 1;
  return (text.length / 4) * 3 - padding;
}

// FNV-1a over the encoded text: a stable 8-digit lowercase hex digest.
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
