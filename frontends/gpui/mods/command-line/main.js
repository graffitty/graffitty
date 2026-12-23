import { View, div, text, h_flex } from "graffitty-ui";
import { props } from "graffitty";

export default class CommandLine extends View {
  render() {
    const p = props();
    // One run, recoloured where the search matched, so typing never moves it.
    const label = div().w(p.address_width).flex_none().overflow_hidden()
      .child(text(p.label ?? "").whitespace_nowrap().highlight(p.indices ?? [], "#ffd078"));
    return h_flex().size_full().gap(24).items_center().text_size(p.font_size).text_color(p.foreground)
      .child(label)
      .child(div().flex_1().min_w(0).truncate().child(p.title ?? ""))
      .child(div().w(p.detail_width).flex_none().truncate().text_color(p.dim).child(p.detail ?? ""));
  }
}
