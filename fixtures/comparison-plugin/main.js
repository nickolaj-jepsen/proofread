// A separately supplied fixture plugin. Its script, not Proofread's binary,
// declares one forge provider, one comparison tool, and one grouping provider,
// and computes the reviews, the comparison, and the review groups. Change the
// revision or the fixture data below, load it again with the same host binary,
// and the same workspace shows different reviews, a different plugin-produced
// result, or a differently organized review.
//
// The forge payload is this script's own data, translated by the host into
// common review data: review identity, context, explicit snapshot pairs, and
// each file side's declared media type, schema, and bytes. The host never
// reads a hosting service; there is no network, credential, or Git access.
//
// The groups name meaning over whichever review the workspace shows: this
// script derives them from the comparisons the host supplies, so the same
// plugin organizes both the built-in sample and its own forge reviews.
//
// The structured artifact is deliberately not text. The host hands this script
// both sides' declared media type, schema, content encoding and approved bytes
// as plain callback data; only this script knows that `PRR1` is a version byte,
// a little-endian field count, and length-prefixed ASCII fields. The host never
// parses or compares the bytes.
//
// Content crosses the runtime boundary as canonical base64 text, in both
// directions, because the runtime marshals a returned value node by node and
// would otherwise spend its whole envelope on one plain number per byte. This
// script encodes its own answers and decodes the host's requests with the
// helpers below; no Node `Buffer` is available or assumed.
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { ComparisonSurface, ForgeReviews, GroupingSurface } from "proofread-native";
import {
  register_comparison_tool,
  register_forge_provider,
  register_grouping_provider,
} from "proofread";

// Change this to see a different result for unchanged input with the same
// host binary: the summary is computed here, not by the host.
const REVISION = "revision 1";

// This fixture declares exactly one forge provider, named here.
const PROVIDER = "fixture-forge";
const PROVIDER_TITLE = "Fixture forge";

const REVIEW_SET_SCHEMA = "proofread.forge-reviews/2";
const CONTRIBUTION = "artifact-diff";

const GROUP_PROVIDER = "fixture-groups";
const GROUP_PROVIDER_TITLE = "Fixture review groups";
const GROUP_SCHEMA = "proofread.review-groups/1";
const GROUP_CONTRACT = 1;
const COMPARISON_CONTRACT = 2;

// Each topic names a meaning the review can be organized around. `keep` decides
// whether a supplied changed file belongs to it; a topic with no matching file
// in the shown review contributes no group at all.
const GROUP_TOPICS = [
  {
    id: "notes",
    title: "Review notes",
    explanation: "Prose that explains the change.",
    keep: (path) => path.endsWith(".md"),
  },
  {
    id: "records",
    title: "Structured records",
    explanation: "Records a specialized comparison parses.",
    keep: (path) => path.endsWith(".record"),
  },
  {
    id: "source",
    title: "Source modules",
    explanation: "The code that carries the behaviour.",
    keep: (path) => path.includes("/src/"),
  },
  {
    id: "everything",
    title: "Complete change set",
    explanation: "Every file this review changes, in its own order.",
    keep: () => true,
  },
];

const MEDIA = "application/vnd.proofread.review-record";
const SCHEMA = "proofread.review-record/1";

// A repository supplies small binary content as opaque approved bytes under one
// generic media type; the host never guesses a format. This tool declares that
// it accepts those bytes and validates its own magic and version below, which is
// what lets a real commit's record reach the same comparison as a forge review.
const OPAQUE_MEDIA = "application/octet-stream";
const OPAQUE_SCHEMA = "git/blob";

const MAGIC = [0x50, 0x52, 0x52, 0x31]; // "PRR1"

// The one content encoding the host contract carries.
const ENCODING = "base64";
const BASE64 =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// Canonical, padded base64. Written here rather than taken from a runtime
// global so a plugin author can see exactly what crosses the boundary.
function base64Encode(bytes) {
  let out = "";
  for (let index = 0; index < bytes.length; index += 3) {
    const b0 = bytes[index] & 0xff;
    const b1 = index + 1 < bytes.length ? bytes[index + 1] & 0xff : 0;
    const b2 = index + 2 < bytes.length ? bytes[index + 2] & 0xff : 0;
    out += BASE64[b0 >> 2];
    out += BASE64[((b0 & 0x03) << 4) | (b1 >> 4)];
    out += index + 1 < bytes.length ? BASE64[((b1 & 0x0f) << 2) | (b2 >> 6)] : "=";
    out += index + 2 < bytes.length ? BASE64[b2 & 0x3f] : "=";
  }
  return out;
}

// One table lookup per character keeps decoding a large side linear; the work
// still runs on the render thread, inside the runtime's layout budget.
const BASE64_VALUES = (() => {
  const table = [];
  for (let code = 0; code < 256; code += 1) table.push(-1);
  for (let index = 0; index < BASE64.length; index += 1) {
    table[BASE64.charCodeAt(index)] = index;
  }
  return table;
})();

// Strict decode: anything that is not canonical base64 is an error this script
// reports, never a silently repaired value.
function base64Decode(text) {
  const bytes = [];
  let buffer = 0;
  let bits = 0;
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);
    if (code === 61) break; // "="
    const value = BASE64_VALUES[code];
    if (value < 0) {
      throw new Error(`invalid base64 character ${JSON.stringify(text[index])}`);
    }
    buffer = (buffer << 6) | value;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      bytes.push((buffer >> bits) & 0xff);
    }
  }
  return bytes;
}

// ASCII bytes of a supplied string, the review content contract's text form.
function textBytes(text) {
  const bytes = [];
  for (let index = 0; index < text.length; index += 1) {
    bytes.push(text.charCodeAt(index) & 0xff);
  }
  return bytes;
}

function textSide(text) {
  return {
    media: "text/plain",
    schema: "text/plain",
    encoding: ENCODING,
    bytes: base64Encode(textBytes(text)),
  };
}

// The fixture's own record format, written here rather than by the host.
function record(fields) {
  const bytes = [...MAGIC, 1];
  bytes.push(fields.length & 0xff, (fields.length >> 8) & 0xff);
  // Appended one byte at a time rather than spread: a field may be tens of
  // kilobytes, and spreading one would exceed the engine's argument limit.
  for (const [key, value] of fields) {
    bytes.push(key.length & 0xff);
    for (const byte of textBytes(key)) bytes.push(byte);
    bytes.push(value.length & 0xff, (value.length >> 8) & 0xff);
    for (const byte of textBytes(value)) bytes.push(byte);
  }
  return bytes;
}

function recordSide(fields) {
  return {
    media: MEDIA,
    schema: SCHEMA,
    encoding: ENCODING,
    bytes: base64Encode(record(fields)),
  };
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

// Builds ordered groups from the supplied review description. Each comparison
// arrives as [id, original, modified, files] and each file as [id, path,
// status]; the references carry those identities back so the host resolves a
// group to the same content rather than to a list position.
function buildGroups(request, contract, source, comparisons) {
  if (contract !== GROUP_CONTRACT) {
    throw new Error(`unsupported review-group contract ${contract}`);
  }
  const groups = [];
  for (const topic of GROUP_TOPICS) {
    const references = [];
    for (const [id, original, modified, files] of comparisons) {
      const selected = files
        .filter(([, path]) => topic.keep(path))
        .map(([fileId]) => fileId);
      if (selected.length === 0) continue;
      references.push({ comparison: id, original, modified, files: selected });
    }
    if (references.length === 0) continue;
    groups.push({
      id: topic.id,
      title: topic.title,
      explanation: `${topic.explanation} ${source} · ${references.length} comparisons · ${REVISION}.`,
      references,
    });
  }
  return { schema: GROUP_SCHEMA, request, groups };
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

// Chunked so a long field stays linear: one character at a time is quadratic in
// the interpreter and would spend the whole layout budget on a large side.
function text(bytes, at, length) {
  let value = "";
  for (let offset = 0; offset < length; offset += 4096) {
    const end = Math.min(offset + 4096, length);
    const codes = [];
    for (let index = offset; index < end; index += 1) {
      codes.push(bytes[at + index] & 0xff);
    }
    value += String.fromCharCode.apply(null, codes);
  }
  return value;
}

// One supplied side, decoded from the host's content encoding. The decoded
// bytes are what this script digests and parses; the encoded text is only how
// they crossed the boundary.
function content(bytes, media, schema, encoding, side) {
  if (encoding !== ENCODING) {
    throw new Error(`${side}: unsupported content encoding ${encoding}`);
  }
  const decoded = base64Decode(bytes);
  return { bytes: decoded, fields: parseRecord(decoded, media, schema, side) };
}

// Parses the fixture's own format; any mismatch is a plugin error the host
// must surface, not a guessed comparison.
function parseRecord(bytes, media, schema, side) {
  // Either this script's own declared format, or the generic opaque bytes a
  // source such as the repository adapter supplies. The declared identity says
  // only where the bytes came from; the magic and version below decide whether
  // they are this tool's record.
  const native = media === MEDIA && schema === SCHEMA;
  const opaque = media === OPAQUE_MEDIA && schema === OPAQUE_SCHEMA;
  if (!native && !opaque) {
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
  originalEncoding,
  originalBytes,
  modifiedMedia,
  modifiedSchema,
  modifiedEncoding,
  modifiedBytes,
) {
  if (contract !== COMPARISON_CONTRACT) {
    throw new Error(`unsupported comparison contract ${contract}`);
  }
  const before = content(
    originalBytes,
    originalMedia,
    originalSchema,
    originalEncoding,
    "original",
  );
  const after = content(
    modifiedBytes,
    modifiedMedia,
    modifiedSchema,
    modifiedEncoding,
    "modified",
  );
  const keys = new Set([...before.fields.keys(), ...after.fields.keys()]);
  const rows = [];
  let changed = 0;
  for (const key of keys) {
    const was = before.fields.get(key) ?? "";
    const is = after.fields.get(key) ?? "";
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
    original_digest: digest(before.bytes),
    modified_digest: digest(after.bytes),
    rows,
  };
}

export default class FixtureComparison extends View {
  init(_props, _cx) {
    // Declares this load's three independent contributions: a forge provider
    // that supplies reviews, a comparison tool that presents artifacts, and a
    // grouping provider that organizes the shown review. Each returns the load
    // token its surface requires.
    this.forgeToken = register_forge_provider(PROVIDER, PROVIDER_TITLE);
    this.groupToken = register_grouping_provider(GROUP_PROVIDER, GROUP_PROVIDER_TITLE);
    this.groups = buildGroups;
    this.token = register_comparison_tool(
      CONTRIBUTION,
      "Fixture artifact comparison",
      MEDIA,
      [OPAQUE_MEDIA],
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
      // The grouping status shares the header row, so the comparison the
      // plugin computes keeps the slot's remaining height even at the
      // minimum window.
      .child(
        h_flex()
          .flex_shrink_0()
          .gap_2()
          .child(
            div()
              .text_sm()
              .text_color(colors.muted_foreground)
              .child(`Fixture plugin · ${REVISION}`),
          )
          .child(
            div()
              .flex_1()
              .min_w_0()
              .child(new GroupingSurface(GROUP_PROVIDER, this.groupToken, this.groups)),
          ),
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
