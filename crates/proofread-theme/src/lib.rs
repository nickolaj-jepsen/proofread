mod code_text;

pub use code_text::{CodeFont, code_font, fixed_width_fonts, set_code_text};

use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig, ThemeMode, ThemeRegistry, try_parse_color};
use gpui_kit::{App, Global, Hsla, Rems, Window, px};

const THEMES: &str = include_str!("theme.json");
const LIGHT: &str = "Proofread Light";
const DARK: &str = "Proofread Dark";

/// It is set here and not in the theme file, because a theme file's font size is
/// applied again on every light or dark change and would undo a zoom.
///
/// The Kit's controls and their text are fractions of it: at 14 its small
/// button is 21 high with text of 12. Text is never set to the base itself but
/// to [`SMALL`], [`BODY`] or [`TITLE`].
pub const BASE_FONT_SIZE: f32 = 14.;

/// A length given as the pixels it takes when the interface is not zoomed.
pub const fn at_base(pixels: f32) -> Rems {
    Rems(pixels / BASE_FONT_SIZE)
}

pub const SMALL: Rems = at_base(12.);

pub const BODY: Rems = at_base(13.);

pub const TITLE: Rems = at_base(15.);

/// The Kit makes a line of code 1.6 times as high as its text: 20 here.
const CODE: f32 = 12.5;

/// From a pane's edge to the text in it. Everything that starts or ends at a
/// pane's edge lines up here: headings, rows, fields, notes and commands.
pub const INSET: Rems = at_base(12.);

/// [`INSET`] inside something that already stands a third of it in: a card's
/// edge of 4, or a row's outer margin and focus border.
pub const INSET_WITHIN: Rems = at_base(8.);

/// A pane's heading row and a file's heading in the diff.
pub const BAND: Rems = at_base(32.);

#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// The surface of what belongs to the review: its header and its lists.
    pub column: Hsla,
    /// Laid over the diff to tell a file's heading from its code. It is
    /// translucent because the Kit paints the heading's own surface.
    pub band: Hsla,
    pub panel: Hsla,
    pub note: Hsla,
    pub finding: Hsla,
    pub warning_fill: Hsla,
    pub warning_text: Hsla,
    pub range_fill: Hsla,
    pub graph_lanes: [Hsla; GRAPH_LANE_COLOURS],
    theme: &'static str,
}

pub const GRAPH_LANE_COLOURS: usize = 6;

/// A pill is tinted with its colour at this opacity and keeps plain text: a
/// ref's lane, or a count of added or removed lines.
pub const REF_TINT: f32 = 0.18;

/// Code in a text field is tinted with the text colour at this opacity, which
/// shows on any surface a field is drawn on, light or dark.
pub const CODE_TINT: f32 = 0.1;

impl Look {
    pub fn lane(&self, lane: usize) -> Hsla {
        self.graph_lanes[lane % GRAPH_LANE_COLOURS]
    }
}

impl Global for Look {}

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
        column: colour("column"),
        band: colour("band"),
        panel: colour("panel"),
        note: colour("note"),
        finding: colour("finding"),
        warning_fill: colour("warning_fill"),
        warning_text: colour("warning_text"),
        range_fill: colour("range_fill"),
        graph_lanes,
        theme: name,
    }
}

pub const NORMAL_ZOOM: u16 = 100;

/// The zoom levels offered, in percent.
const ZOOM_STEPS: [u16; 8] = [80, 90, 100, 110, 125, 150, 175, 200];

/// The zoom in percent. It is read from the theme's font size, which is the
/// only place it is kept.
pub fn zoom(cx: &App) -> u16 {
    (f32::from(Theme::global(cx).font_size) / BASE_FONT_SIZE * 100.).round() as u16
}

/// Sets the zoom of every window, held to what the steps can reach.
pub fn set_zoom(percent: u16, cx: &mut App) {
    let percent = percent.clamp(ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
    if percent != zoom(cx) {
        let size = BASE_FONT_SIZE * f32::from(percent) / 100.;
        Theme::update(cx, |theme| theme.font_size = px(size)); // house-lint: allow raw-px the theme owns the base font size
    }
}

pub fn larger_zoom(cx: &App) -> Option<u16> {
    let now = zoom(cx);
    ZOOM_STEPS.into_iter().find(|step| *step > now)
}

pub fn smaller_zoom(cx: &App) -> Option<u16> {
    let now = zoom(cx);
    ZOOM_STEPS.into_iter().rev().find(|step| *step < now)
}

pub fn install(cx: &mut App) {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(THEMES)
        .expect("theme.json is a valid theme file");
    let registry = ThemeRegistry::global(cx);
    let sized = |name: &str| {
        let mut theme = ThemeConfig::clone(registry.themes().get(name).expect("a bundled theme"));
        theme.mono_font_size = Some(code_text::size_for_the_kit(code_text::NORMAL_SIZE));
        Rc::new(theme)
    };
    let (light, dark) = (sized(LIGHT), sized(DARK));
    Theme::update(cx, |theme| {
        theme.light_theme = Rc::clone(&light);
        theme.dark_theme = Rc::clone(&dark);
        theme.font_size = px(BASE_FONT_SIZE); // house-lint: allow raw-px the theme owns the base font size
    });
    Theme::change(cx.window_appearance(), None, cx);
    restore_selection_fill(cx);
    cx.observe_global::<Theme>(restore_selection_fill).detach();
}

/// The Kit keeps a list's selected fill to a fifth of its colour whenever a
/// theme is applied, so the file's own colour is put back after each change.
/// It changes only what differs: it runs on every change to the theme, its
/// own included.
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

pub fn focus_outline(has_keyboard: bool, theme: &Theme) -> gpui_kit::Hsla {
    if has_keyboard {
        theme.ring
    } else {
        gpui_kit::transparent_black()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    /// As the desktop is, and changing with it.
    #[default]
    System,
    Light,
    Dark,
}

struct ChosenAppearance(Appearance);

impl Global for ChosenAppearance {}

fn appearance(cx: &App) -> Appearance {
    cx.try_global::<ChosenAppearance>()
        .map_or_else(Appearance::default, |chosen| chosen.0)
}

pub fn set_appearance(chosen: Appearance, window: &mut Window, cx: &mut App) {
    if chosen != appearance(cx) {
        cx.set_global(ChosenAppearance(chosen));
        apply_appearance(window, cx);
    }
}

fn apply_appearance(window: &mut Window, cx: &mut App) {
    let mode = match appearance(cx) {
        Appearance::System => return Theme::sync_system_appearance(Some(window), cx),
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    if Theme::global(cx).mode != mode {
        Theme::change(mode, Some(window), cx);
    }
}

/// Keeps the window as light or dark as [`set_appearance`] says, the desktop's
/// own changes included.
pub fn follow_appearance(window: &mut Window, cx: &mut App) {
    apply_appearance(window, cx);
    window.observe_window_appearance(apply_appearance).detach();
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

    #[gpui_kit::test]
    fn the_zoom_steps_up_and_down_and_stops_at_its_ends(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            assert_eq!(zoom(cx), NORMAL_ZOOM);
            let up = |cx: &mut App| larger_zoom(cx).map(|step| set_zoom(step, cx));
            let down = |cx: &mut App| smaller_zoom(cx).map(|step| set_zoom(step, cx));
            for step in &ZOOM_STEPS[3..] {
                up(cx);
                assert_eq!(zoom(cx), *step);
            }
            assert_eq!(larger_zoom(cx), None);
            assert_eq!(zoom(cx), ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
            for step in ZOOM_STEPS.iter().rev().skip(1) {
                down(cx);
                assert_eq!(zoom(cx), *step);
            }
            assert_eq!(smaller_zoom(cx), None);
            assert_eq!(zoom(cx), ZOOM_STEPS[0]);
            set_zoom(NORMAL_ZOOM, cx);
            assert_eq!(Theme::global(cx).font_size, px(BASE_FONT_SIZE)); // house-lint: allow raw-px the theme owns the base font size

            set_zoom(137, cx);
            up(cx);
            assert_eq!(zoom(cx), 150, "a level between two steps goes to the next");
            set_zoom(9000, cx);
            assert_eq!(zoom(cx), ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
        });
    }

    #[gpui_kit::test]
    fn code_lines_take_whole_pixels_at_normal_zoom_in_both_themes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install(cx);
            for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
                Theme::change(appearance, None, cx);
                let theme = Theme::global(cx);
                let text = f32::from(theme.font_size) * f32::from(theme.mono_font_size) / 16.;
                assert!((text - CODE).abs() < 0.001, "{text}");
                assert!((text * 1.6 - 20.).abs() < 0.001, "{text}");
            }
        });
    }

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

    const MIN_SYNTAX_CONTRAST: f64 = 4.5;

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

    #[test]
    fn the_mark_of_a_moved_line_stands_out_on_added_and_removed_lines() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            for line in ["success.background", "danger.background"] {
                let fill = over(colour(line), 0.12, colour("background"));
                let ratio = contrast(colour("info.background"), fill);
                assert!(
                    ratio >= MIN_MARKED_CONTRAST,
                    "{name}: info on {line} has contrast {ratio:.2}"
                );
            }
        }
    }

    #[test]
    fn words_read_on_a_success_or_warning_fill_and_the_fill_stands_out() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            for status in ["success", "warning"] {
                let fill = colour(&format!("{status}.background"));
                for (what, other) in [
                    ("its words", colour(&format!("{status}.foreground"))),
                    ("the surface", colour("background")),
                ] {
                    let ratio = contrast(fill, other);
                    assert!(
                        ratio >= 4.5,
                        "{name}: {status} and {what} have contrast {ratio:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn graph_lane_colours_read_on_plain_and_selected_rows_and_behind_pill_text() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            let plain = parse(theme["proofread"]["column"].as_str().unwrap());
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
                let ratio = contrast(colour("background"), lane);
                assert!(
                    ratio >= MIN_SYNTAX_CONTRAST,
                    "{name}: the checked-out pill's text on {lane_text} has contrast {ratio:.2}"
                );
            }
        }
    }

    #[test]
    fn surfaces_step_apart_and_text_reads_on_each() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            let own = |key: &str| parse(theme["proofread"][key].as_str().unwrap());
            let code = colour("background");
            let surfaces = [
                ("frame", colour("title_bar.background")),
                ("column", own("column")),
                ("code", code),
            ];
            assert_eq!(colour("sidebar.background"), surfaces[0].1);
            let light = |fill| oklab(fill)[0];
            for pair in surfaces.windows(2) {
                let step = light(pair[1].1) - light(pair[0].1);
                assert!(
                    step >= 0.02,
                    "{name}: {} is {step:.3} lighter than {}",
                    pair[1].0,
                    pair[0].0
                );
            }
            // The Kit draws folds at 35% of the muted surface.
            let fold = over(colour("muted.background"), 0.35, code);
            let distance = oklab_distance(fold, code);
            assert!(
                distance >= 0.05,
                "{name}: fold and code are only {distance:.3} apart in OKLab"
            );
            let band = over(own("band"), 1., code);
            let mut read = surfaces.to_vec();
            read.push(("band", band));
            read.push(("fold", fold));
            for (surface, fill) in read {
                for fill in [fill, over(colour("list.hover.background"), 1., fill)] {
                    for key in ["foreground", "muted.foreground"] {
                        let ratio = contrast(colour(key), fill);
                        assert!(
                            ratio >= MIN_SYNTAX_CONTRAST,
                            "{name}: {key} on the {surface} has contrast {ratio:.2}"
                        );
                    }
                }
            }
            for key in ["success.background", "danger.background"] {
                let tint = over(colour(key), REF_TINT.into(), band);
                let ratio = contrast(colour("foreground"), tint);
                assert!(
                    ratio >= MIN_SYNTAX_CONTRAST,
                    "{name}: a {key} count on a file's heading has contrast {ratio:.2}"
                );
            }
        }
    }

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

    #[test]
    fn commit_row_fills_stay_apart_and_keep_their_text_and_pills_readable() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            let plain = parse(theme["proofread"]["column"].as_str().unwrap());
            let hover = over(colour("list.hover.background"), 1., plain);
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
            for (state, fill, floor) in [
                ("plain", plain, 3.),
                ("hover", hover, 3.),
                ("range", range, 3.),
                ("selected", selected, 3.),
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

    #[test]
    fn file_status_glyphs_read_on_the_column_and_selected_text_reads_on_list_active() {
        let file: serde_json::Value = serde_json::from_str(THEMES).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let colour = |key: &str| parse(theme["colors"][key].as_str().unwrap());
            let column = parse(theme["proofread"]["column"].as_str().unwrap());
            let selected = colour("list.active.background");
            let text = colour("foreground");
            let ratio = contrast(text, selected);
            assert!(
                ratio >= MIN_SYNTAX_CONTRAST,
                "{name}: selected file glyph foreground on list.active has contrast {ratio:.2}"
            );
            for key in [
                "success.background",
                "danger.background",
                "warning.background",
                "info.background",
            ] {
                let ratio = contrast(colour(key), column);
                assert!(
                    ratio >= MIN_MARKED_CONTRAST,
                    "{name}: file glyph {key} on column has contrast {ratio:.2}"
                );
            }
        }
    }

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
