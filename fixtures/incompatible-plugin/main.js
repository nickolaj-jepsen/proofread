// Never evaluated: the manifest requires a newer gpui-shell than the host
// embeds, so discovery rejects it before anything runs.
import { View, div } from "gpui-kit";

export default class IncompatibleFixture extends View {
  render(cx) {
    return div().child("unreachable");
  }
}
