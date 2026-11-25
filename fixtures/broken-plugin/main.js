// Deliberately malformed: the load must fail visibly without taking the host
// down, and a later valid load must still work.
import { View } from "gpui-kit";

export default class BrokenFixture extends View {
  render(cx) {
    return v_flex().child("this file never parses";
  }
}
