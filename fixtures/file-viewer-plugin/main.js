// An example of a file viewer: shows a `*.settings.json` file by its keys.
import { View, div } from "gpui-kit";
import { register_file_viewer } from "proofread";

export default class ExampleFileViewer extends View {
  init(_props, _cx) {
    register_file_viewer("settings-keys", "Settings", {
      files: ["*.settings.json"],
      module: "viewer.js",
    });
  }

  render(_cx) {
    return div();
  }
}
