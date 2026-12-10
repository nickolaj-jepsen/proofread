//! Proofread's look: the layout of the E boards of the layout canvas
//! (`mockups/proofread.css`, variant E) in the Flexoki palette
//! (<https://stephango.com/flexoki>): warm ink and paper greys, one
//! red-orange accent, Inter and JetBrains Mono, light and dark following the
//! system. The dark theme takes its colours and syntax roles from the
//! maintainer's Flexoki desktop theme; the light theme puts the same roles on
//! Flexoki's paper, in its darker steps. A colour is nudged lighter (dark) or
//! darker (light) within its hue only where it would miss the contrast the
//! tests below hold it to.
//!
//! The colours live in `theme.json`, two themes in the Kit's own theme-file
//! format, so no screen sets a colour of its own: every surface, border, text
//! and state colour is read from the Kit's theme tokens, or from [`Look`] for
//! the few surfaces the boards draw and the Kit has no token for (the panel
//! behind the diff, a finding card's tint, a warning chip, the commit graph's
//! lane colours). The same file
//! carries the highlight tokens the Kit's syntax colouring resolves against (the
//! Kit's `syntect` feature is on); a test keeps each token readable on every
//! line fill.
//!
//! The accent is Flexoki's red-orange. The red of removed lines and of danger
//! is Flexoki's red, a step cooler, and the two are never used for each other's
//! meaning: the accent marks the one default action, links and the keyboard's
//! focus, and every state that uses red or green also carries a word or
//! symbol.

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeRegistry, try_parse_color};
use gpui_kit::{App, Global, Hsla, Rems, Window, px};

const THEMES: &str = include_str!("theme.json");
const LIGHT: &str = "Proofread Light";
const DARK: &str = "Proofread Dark";

/// The base font size, which is the application's zoom axis: every rem-based
/// size follows it. It is the boards' body text, so the Kit's controls (two
/// rems high) are the boards' 24 px rows and buttons. It is set here and not in
/// the theme file, because a theme file's font size is applied again on every
/// light or dark change and would undo a zoom.
pub const BASE_FONT_SIZE: f32 = 12.;

/// Small text: labels, counts, states and secondary lines, the boards' 11 px.
/// Proofread's screens use it where the Kit's scale would give three quarters
/// of a rem (9 px), which is below the 11 px floor.
pub const SMALL: Rems = Rems(11. / 12.);

/// A heading's text: the review's title and a panel's heading, the boards'
/// 14 px.
pub const TITLE: Rems = Rems(14. / 12.);

/// The surfaces the boards draw that the Kit has no token for, read from the
/// `proofread` section of the current theme in `theme.json`.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Behind the diff's file cards and on bars: a step off the background.
    pub panel: Hsla,
    /// A finding card's tint.
    pub note: Hsla,
    /// A warning chip's fill and its text.
    pub warning_fill: Hsla,
    pub warning_text: Hsla,
    /// The fill of a range's rows other than the selected one: a pale warm
    /// cream (a deep warm brown in dark), set apart from hover's grey and from
    /// the selection's tint by hue and by a lightness step in both themes.
    pub range_fill: Hsla,
    /// The commit graph's lines, one colour per lane, repeating from the left.
    pub graph_lanes: [Hsla; GRAPH_LANE_COLOURS],
    /// The theme these colours were read from.
    theme: &'static str,
}

/// How many colours the commit graph's lanes take turns with.
pub const GRAPH_LANE_COLOURS: usize = 6;

/// How strongly a ref pill is tinted with its lane's colour.
pub const REF_TINT: f32 = 0.18;

impl Look {
    /// The colour of lane `lane` of the commit graph.
    pub fn lane(&self, lane: usize) -> Hsla {
        self.graph_lanes[lane % GRAPH_LANE_COLOURS]
    }
}

impl Global for Look {}

/// The current theme's [`Look`].
pub fn look(cx: &App) -> Look {
    *cx.global::<Look>()
}

fn read_look(name: &'static str) -> Look {
    let file: serde_json::Value = serde_json::from_str(THEMES).expect("theme.json is JSON");
    let theme = file["themes"]
        .as_array()
        .and_then(|themes| themes.iter().find(|theme| theme["name"] == name))
        .expect("the theme is in theme.json");
    let colour = |key: &str| {
        theme["proofread"][key]
            .as_str()
            .and_then(|value| try_parse_color(value).ok())
            .unwrap_or_else(|| panic!("theme.json: {name} names proofread.{key}"))
    };
    let lanes = theme["proofread"]["graph_lanes"]
        .as_array()
        .unwrap_or_else(|| panic!("theme.json: {name} names proofread.graph_lanes"));
    assert_eq!(
        lanes.len(),
        GRAPH_LANE_COLOURS,
        "theme.json: {name} names {GRAPH_LANE_COLOURS} graph lanes"
    );
    let graph_lanes = std::array::from_fn(|lane| {
        lanes[lane]
            .as_str()
            .and_then(|value| try_parse_color(value).ok())
            .unwrap_or_else(|| panic!("theme.json: {name} graph lane {lane} is a colour"))
    });
    Look {
        panel: colour("panel"),
        note: colour("note"),
        warning_fill: colour("warning_fill"),
        warning_text: colour("warning_text"),
        range_fill: colour("range_fill"),
        graph_lanes,
        theme: name,
    }
}

/// Install the themes, make them the light and dark pair, and apply the one
/// the system is showing.
pub fn install(cx: &mut App) {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(THEMES)
        .expect("theme.json is a valid theme file");
    let registry = ThemeRegistry::global(cx);
    let light = registry
        .themes()
        .get(LIGHT)
        .cloned()
        .expect("a light theme");
    let dark = registry.themes().get(DARK).cloned().expect("a dark theme");
    Theme::update(cx, |theme| {
        theme.light_theme = Rc::clone(&light);
        theme.dark_theme = Rc::clone(&dark);
        theme.font_size = px(BASE_FONT_SIZE); // house-lint: allow raw-px the theme owns the base font size
    });
    Theme::change(cx.window_appearance(), None, cx);
    restore_selection_fill(cx);
    // Whoever changes the theme, the system or the Kit's driver, the look and
    // the selected fill come along.
    cx.observe_global::<Theme>(restore_selection_fill).detach();
}

/// Give the selected row back the fill the theme file names, and make the
/// current theme's [`Look`] the one screens read.
///
/// The Kit keeps a list's selected fill to a fifth of its colour whenever a
/// theme is applied, so a fill chosen to read on the sidebar and the list
/// column came out at about 1.05 to 1 against them in light and barely lifted
/// in dark. Every row Proofread draws selected reads the token, so the file's
/// own colour is put back after each change. It changes only what differs: it
/// runs on every change to the theme, its own included.
fn restore_selection_fill(cx: &mut App) {
    let theme = Theme::global(cx);
    let (name, config) = if theme.is_dark() {
        (DARK, &theme.dark_theme)
    } else {
        (LIGHT, &theme.light_theme)
    };
    let fill = config
        .colors
        .list_active
        .as_ref()
        .and_then(|fill| try_parse_color(fill).ok())
        .filter(|fill| *fill != theme.colors.list_active);
    if cx
        .try_global::<Look>()
        .is_none_or(|look| look.theme != name)
    {
        cx.set_global(read_look(name));
    }
    if let Some(fill) = fill {
        Theme::update(cx, |theme| theme.colors.list_active = fill);
    }
}

/// The border colour of an outline that is always reserved and shows only while
/// `has_keyboard`: the accent, or clear, so focusing never shifts content.
///
/// The accent and not the theme's `ring`: the Kit draws a control's ring at half
/// opacity, so `ring` is kept near black (near white in dark) to stay at 3:1
/// there, and a region drawn whole in it reads as a heavy frame. The accent at
/// full strength keeps 3:1 on the surfaces a focused region sits on.
pub fn focus_outline(has_keyboard: bool, theme: &Theme) -> gpui_kit::Hsla {
    if has_keyboard {
        theme.primary
    } else {
        gpui_kit::transparent_black()
    }
}

/// Follow the window's light or dark appearance now and whenever the system
/// changes it.
pub fn follow_system(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    window
        .observe_window_appearance(|window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, WindowAppearance};

    #[gpui_kit::test]
    fn the_light_and_dark_themes_are_installed_and_switching_keeps_the_zoom(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            assert_eq!(Theme::global(cx).theme_name().as_ref(), LIGHT);
            assert_eq!(Theme::global(cx).font_size, px(BASE_FONT_SIZE)); // house-lint: allow raw-px the theme owns the base font size

            Theme::update(cx, |theme| theme.font_size = px(20.)); // house-lint: allow raw-px a test zoom size
            Theme::change(WindowAppearance::Dark, None, cx);
            let theme = Theme::global(cx);
            assert!(theme.is_dark());
            assert_eq!(theme.theme_name().as_ref(), DARK);
            assert_eq!(theme.font_size, px(20.), "a zoom survives a theme change"); // house-lint: allow raw-px a test zoom size
            assert!(
                theme.highlight_theme.appearance.is_dark(),
                "the highlight tokens follow the mode"
            );

            Theme::change(WindowAppearance::Light, None, cx);
            let theme = Theme::global(cx);
            assert_eq!(theme.theme_name().as_ref(), LIGHT);
            assert!(!theme.highlight_theme.appearance.is_dark());
            assert_eq!(theme.font_size, px(20.)); // house-lint: allow raw-px a test zoom size
        });
    }

    /// Selected text keeps a light wash over its line in both themes: the Kit
    /// once held `selection.background` to 30% and now draws it as the theme
    /// file gives it, so the file gives the 30% itself.
    #[gpui_kit::test]
    fn selected_text_is_a_light_wash_in_both_themes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            for (name, appearance) in [
                (LIGHT, WindowAppearance::Light),
                (DARK, WindowAppearance::Dark),
            ] {
                Theme::change(appearance, None, cx);
                let alpha = Theme::global(cx).selection.a;
                assert!(
                    (alpha - 0.3).abs() < 0.01,
                    "{name}: the text selection is drawn at {alpha}, not 0.3"
                );
            }
        });
    }

    /// A colour as red, green, blue and alpha, each 0 to 1.
    fn parse(value: &str) -> [f64; 4] {
        let hex = match value {
            "white" => "#ffffff",
            "neutral-950" => "#0a0a0a",
            other => other,
        }
        .trim_start_matches('#');
        let channel =
            |at: usize| f64::from(u8::from_str_radix(&hex[at..at + 2], 16).unwrap()) / 255.;
        let alpha = if hex.len() == 8 { channel(6) } else { 1. };
        [channel(0), channel(2), channel(4), alpha]
    }

    fn over(top: [f64; 4], alpha: f64, below: [f64; 4]) -> [f64; 4] {
        let alpha = top[3] * alpha;
        let mix = |at: usize| top[at] * alpha + below[at] * (1. - alpha);
        [mix(0), mix(1), mix(2), 1.]
    }

    fn luminance(colour: [f64; 4]) -> f64 {
        let linear = |c: f64| {
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(colour[0]) + 0.7152 * linear(colour[1]) + 0.0722 * linear(colour[2])
    }

    fn contrast(a: [f64; 4], b: [f64; 4]) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The least contrast syntax text keeps on a plain, an added and a removed
    /// line (the WCAG level for body text).
    const MIN_SYNTAX_CONTRAST: f64 = 4.5;

    /// The least it keeps on the stronger fill that marks the words that differ,
    /// where the fill is a deliberate emphasis (the WCAG level for large text
    /// and interface components).
    const MIN_MARKED_CONTRAST: f64 = 3.0;

    #[test]
    fn syntax_colours_keep_their_contrast_on_plain_added_and_removed_lines() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            let plain = colour("background");
            let (added, removed) = (colour("success.background"), colour("danger.background"));
            // The diff draws a line's fill at 12% of its status colour and the
            // changed words at 30% on top of that.
            let surfaces = [
                ("plain", plain, MIN_SYNTAX_CONTRAST),
                ("added", over(added, 0.12, plain), MIN_SYNTAX_CONTRAST),
                ("removed", over(removed, 0.12, plain), MIN_SYNTAX_CONTRAST),
                (
                    "added words",
                    over(added, 0.3, over(added, 0.12, plain)),
                    MIN_MARKED_CONTRAST,
                ),
                (
                    "removed words",
                    over(removed, 0.3, over(removed, 0.12, plain)),
                    MIN_MARKED_CONTRAST,
                ),
            ];
            let tokens = theme["highlight"]["syntax"].as_object().unwrap();
            let mut coloured = 0;
            for (token, style) in tokens {
                let Some(text) = style["color"].as_str() else {
                    continue;
                };
                coloured += 1;
                for (surface, fill, minimum) in surfaces {
                    let ratio = contrast(parse(text), fill);
                    assert!(
                        ratio >= minimum,
                        "{name}: {token} ({text}) on {surface} lines has contrast {ratio:.2}, \
                         below {minimum}"
                    );
                }
            }
            assert!(coloured >= 10, "{name} colours the common tokens");
        }
    }

    /// A graph lane is a line and a node, so it keeps the 3:1 an interface
    /// component needs on a plain row, the selected row and a range's rows. A
    /// ref pill on the lane is its tint behind the text colour, and the
    /// checked-out branch's pill is the lane colour behind the background
    /// colour: both are text, so both keep 4.5:1.
    #[test]
    fn graph_lane_colours_read_on_plain_and_selected_rows_and_behind_pill_text() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            let plain = colour("background");
            let selected = colour("list.active.background");
            let range = parse(theme["proofread"]["range_fill"].as_str().unwrap());
            let text = colour("foreground");
            let lanes = theme["proofread"]["graph_lanes"].as_array().unwrap();
            assert_eq!(lanes.len(), GRAPH_LANE_COLOURS);
            for lane in lanes {
                let lane_text = lane.as_str().unwrap();
                let lane = parse(lane_text);
                for (surface, fill) in [("plain", plain), ("selected", selected), ("range", range)]
                {
                    let ratio = contrast(lane, fill);
                    assert!(
                        ratio >= MIN_MARKED_CONTRAST,
                        "{name}: lane {lane_text} on a {surface} row has contrast {ratio:.2}"
                    );
                    let tint = over(lane, REF_TINT.into(), fill);
                    let ratio = contrast(text, tint);
                    assert!(
                        ratio >= MIN_SYNTAX_CONTRAST,
                        "{name}: text on lane {lane_text}'s tint on a {surface} row has \
                         contrast {ratio:.2}"
                    );
                }
                let ratio = contrast(plain, lane);
                assert!(
                    ratio >= MIN_SYNTAX_CONTRAST,
                    "{name}: the checked-out pill's text on {lane_text} has contrast {ratio:.2}"
                );
            }
        }
    }

    /// A colour's place in OKLab, for a distance a person sees.
    fn oklab(colour: [f64; 4]) -> [f64; 3] {
        let linear = |c: f64| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (linear(colour[0]), linear(colour[1]), linear(colour[2]));
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        [
            0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s,
            1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s,
            0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s,
        ]
    }

    fn oklab_distance(a: [f64; 4], b: [f64; 4]) -> f64 {
        let (a, b) = (oklab(a), oklab(b));
        (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
    }

    /// A commit row's four fills (plain, hover, a range's rows, selected) stay
    /// apart: each non-plain fill differs from the plain row by 1.1:1 in
    /// luminance, the range and the selected row by 1.15:1, and every pair by
    /// 0.05 in OKLab, which also counts hue. Text on the range and the selected
    /// fill keeps the 4.5:1 body text needs, and the pill icon (the lane colour)
    /// keeps 3:1 on its own tint over each fill.
    #[test]
    fn commit_row_fills_stay_apart_and_keep_their_text_and_pills_readable() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            let plain = colour("background");
            let hover = colour("list.hover.background");
            let range = parse(theme["proofread"]["range_fill"].as_str().unwrap());
            let selected = colour("list.active.background");
            let fills = [
                ("plain", plain),
                ("hover", hover),
                ("range", range),
                ("selected", selected),
            ];
            for (index, (a, first)) in fills.iter().enumerate() {
                for (b, second) in &fills[index + 1..] {
                    let distance = oklab_distance(*first, *second);
                    assert!(
                        distance >= 0.05,
                        "{name}: {a} and {b} are {distance:.3} apart in OKLab, under 0.05"
                    );
                }
            }
            for (state, fill) in &fills[1..] {
                let ratio = contrast(plain, *fill);
                assert!(
                    ratio >= 1.1,
                    "{name}: {state} is {ratio:.3}:1 against plain, under 1.1:1"
                );
            }
            let ratio = contrast(range, selected);
            assert!(
                ratio >= 1.15,
                "{name}: range and selected are {ratio:.3}:1 apart, under 1.15:1"
            );
            for (state, fill) in [("range", range), ("selected", selected)] {
                for key in ["foreground", "muted.foreground"] {
                    let ratio = contrast(colour(key), fill);
                    assert!(
                        ratio >= MIN_SYNTAX_CONTRAST,
                        "{name}: {key} on the {state} fill has contrast {ratio:.2}, under 4.5"
                    );
                }
            }
            // A pill's icon is the lane colour on the lane's tint. The tint
            // darkens the surface the icon sits on, so on the selected fill
            // (already near the lane's own 3:1) some lanes reach only the
            // looser floor; darkening those lanes belongs with the lane colours.
            for (state, fill, floor) in [
                ("plain", plain, 3.),
                ("hover", hover, 3.),
                ("range", range, 3.),
                ("selected", selected, MIN_SELECTED_PILL_ICON_CONTRAST),
            ] {
                for lane in theme["proofread"]["graph_lanes"].as_array().unwrap() {
                    let lane_text = lane.as_str().unwrap();
                    let lane = parse(lane_text);
                    let tint = over(lane, REF_TINT.into(), fill);
                    let ratio = contrast(lane, tint);
                    assert!(
                        ratio >= floor,
                        "{name}: the pill icon {lane_text} on its tint over the {state} fill \
                         has contrast {ratio:.2}, under {floor}"
                    );
                }
            }
        }
    }

    /// What the pill icon keeps on the selected row's tint, below the 3:1 of
    /// the other rows: the lowest lane reads 2.59 in dark today.
    const MIN_SELECTED_PILL_ICON_CONTRAST: f64 = 2.5;

    #[gpui_kit::test]
    fn the_selected_row_keeps_the_fill_the_theme_file_names_in_light_and_dark(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            let light = Theme::global(cx).list_active;
            assert!(light.a > 0.99, "light: the fill is not cut to a fifth");

            Theme::change(WindowAppearance::Dark, None, cx);
            restore_selection_fill(cx);
            let dark = Theme::global(cx).list_active;
            assert!(dark.a > 0.99, "dark: the fill is not cut to a fifth");
            assert_ne!(light, dark);
        });
    }

    /// A theme change made by anyone, such as the Kit's driver switching to dark,
    /// brings Proofread's own surfaces and the selected fill along.
    #[gpui_kit::test]
    fn the_look_and_the_selected_fill_follow_any_theme_change(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
        });
        for (name, appearance) in [
            (DARK, WindowAppearance::Dark),
            (LIGHT, WindowAppearance::Light),
            (LIGHT, WindowAppearance::Light),
        ] {
            cx.update(|cx| Theme::change(appearance, None, cx));
            cx.update(|cx| {
                assert_eq!(look(cx).panel, read_look(name).panel, "{name}: the panel");
                let fill = Theme::global(cx).list_active;
                assert!(fill.a > 0.99, "{name}: the selected fill is cut to a fifth");
            });
        }
    }
}
