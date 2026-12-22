// Proofread's bundled notebook viewer: shows which cells of a Jupyter notebook
// changed, and what they put out, without the JSON around them.
import { View, div } from "gpui-kit";
import { declare_headless, register_file_viewer } from "proofread";

export default class Notebooks extends View {
  init(_props, _cx) {
    declare_headless();
    register_file_viewer("cells", "Notebook", { files: ["*.ipynb"], module: "viewer.js" });
  }

  render(_cx) {
    return div();
  }
}
