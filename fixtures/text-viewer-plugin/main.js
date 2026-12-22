// An example of a small file viewer: counts the lines a source file gained and
// lost.
import { View, div } from "gpui-kit";
import { register_file_viewer } from "proofread";

export default class TextViewer extends View {
  init(_props, _cx) {
    register_file_viewer("line-stats", "Line statistics", {
      files: ["*.rs"],
      module: "viewer.js",
    });
  }

  render(_cx) {
    return div();
  }
}
