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
// both sides' declared media type, schema and approved bytes as plain callback
// data; only this script knows that `PRR1` is a version byte, a little-endian
// field count, and length-prefixed ASCII fields. The host never parses or
// compares the bytes.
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

const REVIEW_SET_SCHEMA = "proofread.forge-reviews/1";
const CONTRIBUTION = "artifact-diff";

const GROUP_PROVIDER = "fixture-groups";
const GROUP_PROVIDER_TITLE = "Fixture review groups";
const GROUP_SCHEMA = "proofread.review-groups/1";
const GROUP_CONTRACT = 1;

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
