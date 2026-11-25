// A separately supplied fixture plugin: its script, not Proofread's binary,
// declares the comparison tool and computes the comparison. Change the
// revision below, load it again with the same host binary, and the same
// artifact gets a different plugin-produced result.
//
// The supplied artifact is deliberately not text. The host hands this script
// both sides' declared media type, schema and approved bytes as plain callback
// data; only this script knows that `PRR1` is a version byte, a little-endian
// field count, and length-prefixed ASCII fields. The host never parses or
// compares the bytes.
import { View, div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { ComparisonSurface } from "proofread-comparison";
import { register_comparison_tool } from "proofread";

// Change this to see a different result for unchanged input with the same
// host binary: the summary is computed here, not by the host.
const REVISION = "revision 1";

const MEDIA = "application/vnd.proofread.review-record";
const SCHEMA = "proofread.review-record/1";
const MAGIC = [0x50, 0x52, 0x52, 0x31]; // "PRR1"

// FNV-1a over the supplied bytes, so the host can compare this with its own
// independent oracle for the exact bytes it passed.
function digest(bytes) {
  let hash = 0x811c9dc5;
  for (let index = 0; index < bytes.length; index += 1) {
    hash ^= bytes[index] & 0xff;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function text(bytes, at, length) {
  let value = "";
  for (let index = 0; index < length; index += 1) {
    value += String.fromCharCode(bytes[at + index] & 0xff);
  }
  return value;
}

// Parses the fixture's own format; any mismatch is a plugin error the host
// must surface, not a guessed comparison.
function parseRecord(bytes, media, schema, side) {
  if (media !== MEDIA || schema !== SCHEMA) {
    throw new Error(`${side}: unsupported artifact ${media} (${schema})`);
  }
  if (bytes.length < 7) throw new Error(`${side}: truncated record header`);
  for (let index = 0; index < MAGIC.length; index += 1) {
    if ((bytes[index] & 0xff) !== MAGIC[index]) {
      throw new Error(`${side}: not a PRR1 record`);
    }
  }
  if ((bytes[4] & 0xff) !== 1) {
    throw new Error(`${side}: unsupported record version ${bytes[4] & 0xff}`);
  }
  const count = (bytes[5] & 0xff) | ((bytes[6] & 0xff) << 8);
  let at = 7;
  const fields = new Map();
  for (let index = 0; index < count; index += 1) {
    if (at >= bytes.length) throw new Error(`${side}: truncated field key`);
    const keyLength = bytes[at] & 0xff;
    at += 1;
    if (at + keyLength + 2 > bytes.length) throw new Error(`${side}: truncated field`);
    const key = text(bytes, at, keyLength);
    at += keyLength;
    const valueLength = (bytes[at] & 0xff) | ((bytes[at + 1] & 0xff) << 8);
    at += 2;
    if (at + valueLength > bytes.length) throw new Error(`${side}: truncated field value`);
    fields.set(key, text(bytes, at, valueLength));
    at += valueLength;
  }
  if (at !== bytes.length) throw new Error(`${side}: trailing record bytes`);
  return fields;
}

function compare(
  generation,
  contract,
  comparison,
  _originalSnapshot,
  _modifiedSnapshot,
  path,
  originalMedia,
  originalSchema,
  originalBytes,
  modifiedMedia,
  modifiedSchema,
  modifiedBytes,
) {
  if (contract !== 1) {
    throw new Error(`unsupported comparison contract ${contract}`);
  }
  const before = parseRecord(originalBytes, originalMedia, originalSchema, "original");
  const after = parseRecord(modifiedBytes, modifiedMedia, modifiedSchema, "modified");
  const keys = new Set([...before.keys(), ...after.keys()]);
  const rows = [];
  let changed = 0;
  for (const key of keys) {
    const was = before.get(key) ?? "";
    const is = after.get(key) ?? "";
    if (was === is) continue;
    changed += 1;
    if (rows.length < 32) {
      rows.push({ text: `${key}: ${was} → ${is}`.slice(0, 200), changed: true });
    }
  }
  return {
    schema: "proofread.comparison-result/1",
    request: generation,
    summary: `${path}: ${REVISION} · ${changed} changed fields · ${comparison}`,
    original_digest: digest(originalBytes),
    modified_digest: digest(modifiedBytes),
    rows,
  };
}

export default class FixtureComparison extends View {
  init(_props, _cx) {
    // Declares the contribution for this load, its artifact media type, and
    // the load token the host-issued comparison surface requires.
    this.token = register_comparison_tool(
      "artifact-diff",
      "Fixture artifact comparison",
      MEDIA,
    );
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
