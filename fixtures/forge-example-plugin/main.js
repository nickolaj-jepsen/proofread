// Example forge provider: the smallest provider that opens a review.
//
// Contract: docs/plugins/forge-providers.md (schema `proofread.forge-reviews/2`,
// operations `list`, `open`, `threads`, `reply`, `revisions`, `commits`, `submit`). Run it:
// docs/plugins/README.md, "Run an example".
//
// This provider declares ONE operation, `open`, and answers it with data of its
// own: it has no network capability and never needs one. Because it declares
// nothing else, Proofread never asks it for the discussion, a reply, a revision
// check, the pull request's commits or a submission, and says in words, naming this provider, that it does
// not support them. To support more, add the operation to `operations` below and
// answer its `kind` in `provide` (the bundled `plugins/github` does all of them).
//
// Try it: choose "Review pull request…", paste https://forge.example.test/acme/widgets/pull/7
import { View, div } from "gpui-kit";
import { ForgeReviews } from "proofread-native";
import { register_forge_provider } from "proofread";

const PROVIDER = "example-forge";
const PROVIDER_TITLE = "Example forge";
const HOST = "forge.example.test";

const BASE = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const HEAD = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const MERGE_BASE = "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3";

const BASE64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// File content crosses the boundary as canonical, padded base64 text.
function base64(text) {
  let out = "";
  for (let i = 0; i < text.length; i += 3) {
    const b0 = text.charCodeAt(i) & 0xff;
    const b1 = i + 1 < text.length ? text.charCodeAt(i + 1) & 0xff : 0;
    const b2 = i + 2 < text.length ? text.charCodeAt(i + 2) & 0xff : 0;
    out += BASE64[b0 >> 2] + BASE64[((b0 & 3) << 4) | (b1 >> 4)];
    out += i + 1 < text.length ? BASE64[((b1 & 15) << 2) | (b2 >> 6)] : "=";
    out += i + 2 < text.length ? BASE64[b2 & 63] : "=";
  }
  return out;
}

const side = (text) => ({
  media: "text/plain",
  schema: "text/plain",
  encoding: "base64",
  bytes: base64(text),
});

function review() {
  return {
    id: "acme/widgets#7",
    title: "Fix the widget label",
    context: "open · Ada · main <- fix-label",
    description: "Renames the label of the widget.",
    // The revisions the review is pinned to. Roles "Base" and "Head" are what
    // findings and handoffs name; "Merge base" is optional.
    revisions: [
      { role: "Base", name: "main", id: BASE },
      { role: "Head", name: "fix-label", id: HEAD },
      { role: "Merge base", name: "merge base", id: MERGE_BASE },
    ],
    comparisons: [
      {
        id: "pull-7",
        original: { id: MERGE_BASE, label: "merge base" },
        modified: { id: HEAD, label: "fix-label" },
        files: [
          {
            path: "src/widget.js",
            original: side("export const label = 'widgt';\n"),
            modified: side("export const label = 'widget';\n"),
          },
        ],
      },
    ],
  };
}

// Called with (generation, provider, operationJson, responsesJson, cx). Only
// operations declared in `operations` are ever asked for.
function provide(generation, provider, operationText, _responsesText, _cx) {
  const operation = JSON.parse(operationText);
  if (operation.kind !== "open") {
    throw new Error(`example forge was asked for ${operation.kind}, which it never declared`);
  }
  return {
    schema: "proofread.forge-reviews/2",
    request: generation,
    provider,
    reviews: [review()],
  };
}

export default class ExampleForge extends View {
  init(_props, _cx) {
    this.token = register_forge_provider(PROVIDER, PROVIDER_TITLE, {
      operations: ["open"],
      hosts: [HOST],
    });
    this.provide = provide;
  }

  render(_cx) {
    return div().child(new ForgeReviews(PROVIDER, this.token, this.provide));
  }
}
