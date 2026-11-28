// Example comparison viewer: counts the lines a text file gained and lost.
//
// Contract: docs/plugins/comparison-tools.md (comparison tools, versioned
// `proofread.comparison-result/1`). Run it: docs/plugins/README.md, "Run an
// example".
//
// It declares one comparison tool for `text/plain`, the media type every text
// file of a local branch review and of a pull request carries, so it can be
// chosen ("Show as") on any text file of any review, whichever forge supplied
// it. The host hands over the selected file's two sides as canonical base64
// text; this script decodes them, computes its own answer and returns plain
// data. The host never reads the bytes and never substitutes another file.
import { View, div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { ComparisonSurface } from "proofread-native";
import { register_comparison_tool } from "proofread";

const TOOL = "line-stats";
const MEDIA = "text/plain";
// The comparison request contract this script was written for; the host passes
// its own as the second callback argument and this script refuses another.
const CONTRACT = 2;

const BASE64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// Strict base64 decoding of ASCII text (enough for an example).
function decodeText(encoded) {
  let out = "";
  let buffer = 0;
  let bits = 0;
  for (const char of encoded) {
    if (char === "=") break;
    const value = BASE64.indexOf(char);
    if (value < 0) throw new Error(`invalid base64 character ${JSON.stringify(char)}`);
    buffer = ((buffer << 6) | value) & 0xffffff;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out += String.fromCharCode((buffer >> bits) & 0xff);
    }
  }
  return out;
}

function linesOf(text) {
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

// FNV-1a over the decoded text: the digest the result must carry (eight or
// more lowercase hex digits).
function digest(text) {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function count(lines) {
  const counts = new Map();
  for (const line of lines) counts.set(line, (counts.get(line) ?? 0) + 1);
  return counts;
}

// Arguments, in order: generation, contract, comparison id, the two snapshot
// ids, the file path, then each side's media type, schema, encoding and bytes.
function compute(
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
  const original = decodeText(originalBytes);
  const modified = decodeText(modifiedBytes);
  const before = linesOf(original);
  const after = linesOf(modified);
  const was = count(before);
  const is = count(after);
  const rows = [];
  let added = 0;
  let removed = 0;
  for (const [line, times] of is) {
    const gained = times - (was.get(line) ?? 0);
    if (gained > 0) {
      added += gained;
      rows.push({ text: `+ ${line}`, changed: true });
    }
  }
  for (const [line, times] of was) {
    const lost = times - (is.get(line) ?? 0);
    if (lost > 0) {
      removed += lost;
      rows.push({ text: `- ${line}`, changed: true });
    }
  }
  return {
    schema: "proofread.comparison-result/1",
    request: generation,
    summary: `${path}: line statistics · ${before.length} lines → ${after.length} lines (+${added} -${removed})`,
    original_digest: digest(original),
    modified_digest: digest(modified),
    rows: rows.slice(0, 32),
  };
}

export default class TextViewer extends View {
  init(_props, _cx) {
    // Returns the load token the surface below must echo.
    this.token = register_comparison_tool(TOOL, "Line statistics", MEDIA);
    this.compute = compute;
  }

  render(cx) {
    const colors = cx.theme().colors;
    return v_flex()
      .size_full()
      .p_2()
      .bg(colors.background)
      .text_color(colors.foreground)
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(new ComparisonSurface(TOOL, this.token, this.compute)),
      );
  }
}
