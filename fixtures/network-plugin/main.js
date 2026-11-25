// Never executed in the acceptance tests: the sheet must show every requested
// authority first, and denial must leave this code unrun.
import { View, div } from "gpui-kit";

export default class NetworkFixture extends View {
  render(cx) {
    return div().child("network fixture view");
  }
}
