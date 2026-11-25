// A separately supplied fixture plugin. Its script, not Proofread's binary,
// declares one forge provider and one comparison tool, and computes both the
// reviews and the comparison. Change the revision or the fixture data below,
// load it again with the same host binary, and the same workspace shows
// different reviews or a different plugin-produced result.
//
// The forge payload is this script's own data, translated by the host into
// common review data: review identity, context, explicit snapshot pairs, and
// each file side's declared media type, schema, and bytes. The host never
// reads a hosting service; there is no network, credential, or Git access.
//
// The structured artifact is deliberately not text. The host hands this script
// both sides' declared media type, schema and approved bytes as plain callback
// data; only this script knows that `PRR1` is a version byte, a little-endian
// field count, and length-prefixed ASCII fields. The host never parses or
// compares the bytes.
import { View, div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { ComparisonSurface, ForgeReviews } from "proofread-native";
import { register_comparison_tool, register_forge_provider } from "proofread";

// Change this to see a different result for unchanged input with the same
// host binary: the summary is computed here, not by the host.
const REVISION = "revision 1";

// This fixture declares exactly one forge provider, named here.
const PROVIDER = "fixture-forge";
const PROVIDER_TITLE = "Fixture forge";

const REVIEW_SET_SCHEMA = "proofread.forge-reviews/1";
const CONTRIBUTION = "artifact-diff";

const MEDIA = "application/vnd.proofread.review-record";
const SCHEMA = "proofread.review-record/1";
const MAGIC = [0x50, 0x52, 0x52, 0x31]; // "PRR1"

// ASCII bytes of a supplied string, the review content contract's text form.
function textBytes(text) {
  const bytes = [];
  for (let index = 0; index < text.length; index += 1) {
    bytes.push(text.charCodeAt(index) & 0xff);
  }
  return bytes;
}

function textSide(text) {
  return { media: "text/plain", schema: "text/plain", bytes: textBytes(text) };
}

// The fixture's own record format, written here rather than by the host.
function record(fields) {
  const bytes = [...MAGIC, 1];
  bytes.push(fields.length & 0xff, (fields.length >> 8) & 0xff);
  for (const [key, value] of fields) {
    bytes.push(key.length & 0xff);
    bytes.push(...textBytes(key));
    bytes.push(value.length & 0xff, (value.length >> 8) & 0xff);
    bytes.push(...textBytes(value));
  }
  return bytes;
}

function recordSide(fields) {
  return { media: MEDIA, schema: SCHEMA, bytes: record(fields) };
}

function file(path, original, modified) {
  return { path, original, modified };
}

function comparison(id, originalId, originalLabel, modifiedId, modifiedLabel, files) {
  return {
    id,
    original: { id: originalId, label: originalLabel },
    modified: { id: modifiedId, label: modifiedLabel },
    files,
  };
}

function review(id, title, context, comparisons) {
  return { id, title, context, comparisons };
}

const RECORD_V1 = [
  ["title", "Fixture forge review record"],
  ["status", "draft"],
  ["reviewers", "2"],
];

const RECORD_V2 = [
  ["title", "Fixture forge review record"],
  ["status", "review"],
  ["reviewers", "3"],
  ["owner", "grace"],
];

const DOC_V1 = "# Fixture forge review\n\n- Supplied by the plugin's forge provider.\n";

const DOC_V2 =
  "# Fixture forge review\n\n- Supplied by the plugin's forge provider.\n- The plugin computed this review data.\n";

// The reviews this provider supplies. The workspace lists them through its own
// history and detail regions; this script contributes data, not a view tree.
function forgeReviews() {
  return [
    review(
      "octo/proofread#12",
      "Add the forge review fixture",
      "open · Ada Lovelace · main ← forge/review-12",
      [
        comparison(
          "review-12/v1",
          "main",
          "main@1a2b3c4",
          "review-12",
          "review-12@5d6e7f8",
          [
            file("docs/forge.md", textSide(DOC_V1), textSide(DOC_V2)),
            file(
              "fixtures/forge.record",
              recordSide(RECORD_V1),
              recordSide(RECORD_V2),
            ),
          ],
        ),
        comparison(
          "review-12/v2",
          "review-12",
          "review-12@5d6e7f8",
          "review-12",
          "review-12@9a0b1c2",
          [
            file(
              "docs/forge.md",
              textSide(DOC_V2),
              textSide(`${DOC_V2}- Tightened the review note.\n`),
            ),
          ],
        ),
      ],
    ),
    review(
      "octo/proofread#13",
      "Merge backport with no changes",
      "merged · Grace Hopper · main ← backport/empty",
      [
        comparison(
          "review-13/empty",
          "main",
          "main@9a0b1c2",
          "backport",
          "backport/empty",
          [],
        ),
      ],
    ),
  ];
}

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
    // Declares this load's two independent contributions: a forge provider
    // that supplies reviews, and a comparison tool that presents artifacts.
    // Each returns the load token its surface requires.
    this.forgeToken = register_forge_provider(PROVIDER, PROVIDER_TITLE);
    this.token = register_comparison_tool(
      CONTRIBUTION,
      "Fixture artifact comparison",
      MEDIA,
    );
    this.compute = compare;
    this.provide = (generation, provider, _cx) => {
      if (provider !== PROVIDER) {
        throw new Error(`unknown forge provider ${provider}`);
      }
      return {
        schema: REVIEW_SET_SCHEMA,
        request: generation,
        provider,
        reviews: forgeReviews(),
      };
    };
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
          .child(`Fixture plugin · ${REVISION}`),
      )
      .child(new ForgeReviews(PROVIDER, this.forgeToken, this.provide))
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(new ComparisonSurface(CONTRIBUTION, this.token, this.compute)),
      );
  }
}
