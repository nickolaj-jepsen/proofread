// Proofread's bundled lockfile viewer: says which packages a lockfile's change
// adds, removes and moves to another version.
import { View, div } from "gpui-kit";
import { declare_headless, register_file_viewer } from "proofread";

export default class Lockfiles extends View {
  init(_props, _cx) {
    declare_headless();
    register_file_viewer("packages", "Packages", {
      files: [
        "Cargo.lock",
        "uv.lock",
        "poetry.lock",
        "flake.lock",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "go.sum",
        "composer.lock",
        "Gemfile.lock",
      ],
      module: "viewer.js",
    });
  }

  render(_cx) {
    return div();
  }
}
