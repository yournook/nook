use std::ffi::OsStr;

use nook_test_support::assert_golden;
use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier, Style};
use terminal_colorsaurus::ThemeMode;

use super::{BESIDE_THE_LIST, DARK, Depth, Hue, LIGHT, Scheme, Theme, nearest};

fn choose(no_color: Option<&str>, term: Option<&str>, answer: Option<ThemeMode>) -> Scheme {
    Scheme::choose(no_color.map(OsStr::new), term.map(OsStr::new), || answer)
}

#[test]
fn the_background_of_the_terminal_chooses_between_dark_and_light() {
    assert_eq!(
        choose(None, Some("xterm-256color"), Some(ThemeMode::Dark)),
        Scheme::Dark
    );
    assert_eq!(
        choose(None, Some("xterm-256color"), Some(ThemeMode::Light)),
        Scheme::Light
    );
    assert_eq!(choose(None, Some("xterm-256color"), None), Scheme::Dark);
}

#[test]
fn no_color_that_is_not_empty_and_a_dumb_terminal_make_it_plain_without_asking() {
    let never_asked = |no_color, term| {
        Scheme::choose(no_color, term, || panic!("the terminal must not be asked"))
    };

    assert_eq!(
        never_asked(Some(OsStr::new("1")), Some(OsStr::new("xterm"))),
        Scheme::Plain
    );
    assert_eq!(never_asked(None, Some(OsStr::new("dumb"))), Scheme::Plain);
    assert_eq!(choose(Some(""), None, None), Scheme::Dark, "empty is unset");
}

#[test]
fn the_exact_colors_are_used_only_where_the_terminal_says_that_it_has_them() {
    let depth = |value: Option<&str>| Depth::of(value.map(OsStr::new));

    assert_eq!(depth(Some("truecolor")), Depth::Exact);
    assert_eq!(depth(Some("24bit")), Depth::Exact);
    assert_eq!(depth(Some("yes")), Depth::Fixed);
    assert_eq!(depth(None), Depth::Fixed);
}

#[test]
fn both_sets_of_colors_are_those_of_the_design() {
    let design = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/terminal-ui-design.md"
    );
    let design = std::fs::read_to_string(design).unwrap();
    // | `ground` | `#1e1e2e` | `#eff1f5` | The background of ... |
    let table: Vec<(&str, u32, u32)> = design
        .lines()
        .filter_map(|line| {
            let mut cells = line
                .split('|')
                .skip(1)
                .map(|cell| cell.trim().trim_matches('`'));
            let name = cells.next()?;
            let mut color = || u32::from_str_radix(cells.next()?.strip_prefix('#')?, 16).ok();
            Some((name, color()?, color()?))
        })
        .collect();

    let names = Hue::ALL.map(|hue| format!("{hue:?}").to_lowercase());
    let ours: Vec<(&str, u32, u32)> = names
        .iter()
        .zip(DARK.into_iter().zip(LIGHT))
        .map(|(name, (dark, light))| (&**name, dark, light))
        .collect();
    assert_eq!(ours, table);
}

#[test]
fn a_color_is_rounded_to_the_nearest_fixed_one_and_never_to_one_of_a_theme() {
    let of = |value| nearest(Color::from_u32(value));

    assert_eq!(of(0x0000_0000), Color::Indexed(16));
    assert_eq!(of(0x00ff_ffff), Color::Indexed(231));
    assert_eq!(of(0x00ff_0000), Color::Indexed(196));
    assert_eq!(of(0x005f_87af), Color::Indexed(67));
    assert_eq!(of(0x0008_0808), Color::Indexed(232));
    assert_eq!(of(0x00ee_eeee), Color::Indexed(255));
    assert_eq!(of(DARK[Hue::Red as usize]), Color::Indexed(211));
}

/// What each style of `theme` gives to a letter, for every hue. The value of a color is that
/// which the terminal gets.
fn table(theme: Theme) -> String {
    let look = |style: Style, kept: u32| {
        let mut cell = Cell::new("x");
        cell.set_style(style);
        if kept < 100 {
            theme.fade(&mut cell, kept);
        }
        theme.fit(std::slice::from_mut(&mut cell));
        let value = |color| match color {
            Color::Reset => "-".to_owned(),
            Color::Indexed(index) => index.to_string(),
            color => color.to_string().to_lowercase(),
        };
        let modifier = format!("{:?}", cell.modifier).to_lowercase();
        let modifier = modifier.trim_start_matches("none").replace(" | ", "+");
        let colors = format!("{} on {}", value(cell.fg), value(cell.bg));
        let colors = colors.replace("- on -", "").replace(" on -", "");
        let both = format!("{colors} {modifier}").trim().to_owned();
        if both.is_empty() {
            "-".to_owned()
        } else {
            both
        }
    };
    let row = |cells: [String; 7]| {
        let [name, fg, bold, edge, ground, filled, faded] = cells;
        let row = format!("{name:8} {fg:8} {bold:13} {edge:8} {ground:19} {filled:19} {faded}");
        format!("{}\n", row.trim_end())
    };
    let names = [
        "hue",
        "fg",
        "bold",
        "edge",
        "ground",
        "filled",
        "filled, faded",
    ];
    let mut out = row(names.map(str::to_owned));
    for hue in Hue::ALL {
        out += &row([
            format!("{hue:?}").to_lowercase(),
            look(theme.fg(hue), 100),
            look(theme.bold(hue), 100),
            look(theme.edge(hue), 100),
            look(theme.ground(hue), 100),
            look(theme.filled(hue), 100),
            look(theme.filled(hue), BESIDE_THE_LIST),
        ]);
    }
    out + "\nselected " + &look(theme.selected(), 100) + "\n"
}

/// The screens in the golden files have the dark colors, so this is what checks the others.
#[test]
fn every_style_has_its_look_in_light_in_256_colors_and_without_colors() {
    for (name, scheme, depth) in [
        ("light", Scheme::Light, Depth::Exact),
        ("256", Scheme::Dark, Depth::Fixed),
        ("plain", Scheme::Plain, Depth::Exact),
    ] {
        let folder = env!("CARGO_MANIFEST_DIR");
        let file = format!("{folder}/tests/golden/theme-{name}.txt");
        assert_golden(file, &table(Theme::new(scheme, depth)));
    }
}

#[test]
fn without_colors_what_only_a_color_says_is_bold_or_reversed() {
    let theme = Theme::new(Scheme::Plain, Depth::Exact);
    for hue in Hue::ALL {
        assert!(theme.edge(hue).add_modifier.contains(Modifier::BOLD));
        assert!(theme.filled(hue).add_modifier.contains(Modifier::REVERSED));
    }
    // What is selected can be on something reversed.
    let selected = theme.selected().add_modifier;
    assert!(selected.contains(Modifier::REVERSED | Modifier::UNDERLINED));
}
