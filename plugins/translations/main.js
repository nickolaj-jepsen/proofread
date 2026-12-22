// Proofread's bundled translation viewer: says which strings of a gettext file
// changed, without the line references that move with the code.
import { View, div } from "gpui-kit";
import { declare_headless, register_file_viewer } from "proofread";

export default class Translations extends View {
  init(_props, _cx) {
    declare_headless();
    register_file_viewer("strings", "Translations", {
      files: ["*.po", "*.pot"],
      module: "viewer.js",
    });
  }

  render(_cx) {
    return div();
  }
}
