// A separately supplied fixture plugin: its script, not Proofread's binary,
// draws the view. Change the text below, load it again with the same host
// binary, and the plugin slot shows the change.
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";

const ROWS = [
  ["alpha", "alpha"],
  ["beta", "BETA"],
  ["gamma", "gamma"],
];

export default class FixtureComparison extends View {
  render(cx) {
    const colors = cx.theme().colors;
    return v_flex()
      .size_full()
      .p_3()
      .gap_2()
      .bg(colors.background)
      .text_color(colors.foreground)
      .child(
        div()
          .text_sm()
          .text_color(colors.muted_foreground)
          .child("Fixture artifact comparison · revision 1"),
      )
      .child(
        h_flex()
          .flex_1()
          .gap_2()
          .child(
            v_flex()
              .flex_1()
              .p_2()
              .gap_1()
              .rounded(6)
              .bg(colors.muted)
              .child(div().text_xs().text_color(colors.muted_foreground).child("Original"))
              .children(ROWS.map(([original]) => div().text_sm().child(original))),
          )
          .child(
            v_flex()
              .flex_1()
              .p_2()
              .gap_1()
              .rounded(6)
              .bg(colors.muted)
              .child(div().text_xs().text_color(colors.muted_foreground).child("Modified"))
              .children(ROWS.map(([, modified]) => div().text_sm().child(modified))),
          ),
      );
  }
}
