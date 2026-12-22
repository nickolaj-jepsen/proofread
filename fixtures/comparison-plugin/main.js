// A separately supplied fixture plugin. Its script, not Proofread's binary,
// declares one forge provider, one file viewer, and one grouping provider, and
// computes the reviews and the review groups. viewer.js reads the records.
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { ForgeReviews, GroupingSurface } from "proofread-native";
import {
  register_file_viewer,
  register_forge_provider,
  register_grouping_provider,
} from "proofread";

// Change this to see a different result for unchanged input with the same
// host binary: the summary is computed here, not by the host.
const REVISION = "revision 1";

const PROVIDER = "fixture-forge";
const PROVIDER_TITLE = "Fixture forge";

const REVIEW_SET_SCHEMA = "proofread.forge-reviews/2";

const GROUP_PROVIDER = "fixture-groups";
const GROUP_PROVIDER_TITLE = "Fixture review groups";
const GROUP_SCHEMA = "proofread.review-groups/1";
const GROUP_CONTRACT = 1;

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
    explanation: "Records a file viewer parses.",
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

const ENCODING = "base64";
const BASE64 =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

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

export default class FixtureComparison extends View {
  init(_props, _cx) {
    this.forgeToken = register_forge_provider(PROVIDER, PROVIDER_TITLE);
    this.groupToken = register_grouping_provider(GROUP_PROVIDER, GROUP_PROVIDER_TITLE);
    this.groups = buildGroups;
    register_file_viewer("records", "Fixture records", {
      files: ["*.record"],
      module: "viewer.js",
    });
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
      .child(new ForgeReviews(PROVIDER, this.forgeToken, this.provide));
  }
}
