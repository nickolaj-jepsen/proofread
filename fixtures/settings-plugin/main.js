// Example of declared settings: a handoff format that writes what it reads.
import { View, div } from "gpui-kit";
import { HandoffFormatter } from "proofread-native";
import {
  claim_settings,
  declare_headless,
  read_setting,
  register_handoff_format,
} from "proofread";

const FORMAT = "settings";
const MEDIA_TYPE = "text/markdown";

// The text itself has no place in a document.
function describeSecret(secret) {
  return secret === null ? "none" : `${secret.length} characters`;
}

export default class ExampleSettings extends View {
  init(_props, _cx) {
    declare_headless();
    this.token = register_handoff_format(FORMAT, "Settings", MEDIA_TYPE);
    // Only this load knows the handle, so no other plugin can read with it.
    const settings = claim_settings();
    const read = (key) => `${key}: ${JSON.stringify(read_setting(settings, key))}`;
    this.format = (request, _contract, _document) => ({
      schema: "proofread.handoff-document/1",
      request,
      media_type: MEDIA_TYPE,
      file_name: "settings.md",
      text: ["greeting", "tone", "rows", "wait", "signed", "folder"]
        .map((key) => `${read(key)}\n`)
        .concat(`api_key: ${describeSecret(read_setting(settings, "api_key"))}\n`)
        .join(""),
    });
  }

  render(_cx) {
    return div().child(new HandoffFormatter(FORMAT, this.token, this.format));
  }
}
