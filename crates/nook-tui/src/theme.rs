//! The colors of the UI, by name, and what a terminal can show of them.
//!
//! The two sets are those of `docs/terminal-ui-design.md`, and a test compares
//! them with it. Everything is drawn with the exact colors. For a terminal with
//! 256 colors they are rounded at the very end, so that a faded color is mixed
//! from exact ones too. Without colors, a [`Theme`] gives bold, dim, and reversed
//! text in their place.

use std::ffi::OsStr;

use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier, Style};
use terminal_colorsaurus::{QueryOptions, ThemeMode};

/// Which set of colors to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scheme {
    /// For a dark background.
    Dark,
    /// For a light background.
    Light,
    /// No color.
    Plain,
}

impl Scheme {
    fn choose(
        no_color: Option<&OsStr>,
        term: Option<&OsStr>,
        ask: impl FnOnce() -> Option<ThemeMode>,
    ) -> Self {
        if no_color.is_some_and(|value| !value.is_empty()) || term == Some(OsStr::new("dumb")) {
            return Self::Plain;
        }
        match ask() {
            Some(ThemeMode::Light) => Self::Light,
            Some(ThemeMode::Dark) | None => Self::Dark,
        }
    }
}

/// How many colors the terminal has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Depth {
    /// Every color, as 24 bits.
    Exact,
    /// 256 colors.
    Fixed,
}

impl Depth {
    fn of(colorterm: Option<&OsStr>) -> Self {
        if colorterm.is_some_and(|value| value == "truecolor" || value == "24bit") {
            Self::Exact
        } else {
            Self::Fixed
        }
    }
}

/// A color by what it is for. The design says where each one is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hue {
    Ground,
    Panel,
    Surface,
    Hover,
    Text,
    Dim,
    Line,
    Red,
    Yellow,
    Green,
    Blue,
    Cyan,
    Mauve,
    Ink,
    Added,
    Removed,
    Note,
}

/// The colors as `0xrrggbb`, in the order of [`Hue`].
type Palette = [u32; 17];

const DARK: Palette = [
    0x001e_1e2e,
    0x0018_1825,
    0x0031_3244,
    0x0045_475a,
    0x00cd_d6f4,
    0x008d_92ab,
    0x0058_5b70,
    0x00f3_8ba8,
    0x00f9_e2af,
    0x00a6_e3a1,
    0x0089_b4fa,
    0x0094_e2d5,
    0x00cb_a6f7,
    0x0011_111b,
    0x0026_382f,
    0x0040_2a36,
    0x003a_3527,
];

const LIGHT: Palette = [
    0x00ef_f1f5,
    0x00e6_e9ef,
    0x00cc_d0da,
    0x00bc_c0cc,
    0x003c_3f58,
    0x006c_6f85,
    0x009c_a0b0,
    0x00c2_0c35,
    0x008f_5a00,
    0x002b_7a1b,
    0x001e_5ce0,
    0x000f_7478,
    0x007a_2fd6,
    0x00ff_ffff,
    0x00d5_ecd0,
    0x00f5_d5dc,
    0x00f3_e5c3,
];

/// How much of a color stays behind an open task, in percent. The rest of the way
/// it goes to the ground.
pub(crate) const BEHIND_A_TASK: u32 = 35;

/// The same for the board while the list of projects has the keys.
pub(crate) const BESIDE_THE_LIST: u32 = 50;

/// The styles that everything is drawn with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Theme {
    /// `None` without colors.
    palette: Option<&'static Palette>,
    depth: Depth,
}

impl Theme {
    pub(crate) fn new(scheme: Scheme, depth: Depth) -> Self {
        let palette = match scheme {
            Scheme::Dark => Some(&DARK),
            Scheme::Light => Some(&LIGHT),
            Scheme::Plain => None,
        };
        Self { palette, depth }
    }

    /// The theme for this environment. With `NO_COLOR` set and not empty, or
    /// `TERM=dumb`, it has no colors and the terminal is not asked. Otherwise the
    /// terminal is asked for its background, and one that does not answer gets
    /// the dark colors.
    pub(crate) fn detect(
        no_color: Option<&OsStr>,
        term: Option<&OsStr>,
        colorterm: Option<&OsStr>,
    ) -> Self {
        let scheme = Scheme::choose(no_color, term, || {
            terminal_colorsaurus::theme_mode(QueryOptions::default()).ok()
        });
        Self::new(scheme, Depth::of(colorterm))
    }

    fn color(self, hue: Hue) -> Option<Color> {
        self.palette
            .map(|palette| Color::from_u32(palette[hue as usize]))
    }

    pub(crate) fn has_colors(self) -> bool {
        self.palette.is_some()
    }

    /// Text or lines in a color, on what is there.
    pub(crate) fn fg(self, hue: Hue) -> Style {
        match (self.color(hue), hue) {
            (Some(color), _) => Style::new().fg(color),
            (None, Hue::Dim | Hue::Line) => Style::new().add_modifier(Modifier::DIM),
            (None, _) => Style::new(),
        }
    }

    /// The same in bold.
    pub(crate) fn bold(self, hue: Hue) -> Style {
        self.fg(hue).add_modifier(Modifier::BOLD)
    }

    /// The border of the part that has the keys. Without colors it is bold.
    pub(crate) fn edge(self, hue: Hue) -> Style {
        match self.palette {
            Some(_) => self.fg(hue),
            None => self.bold(hue),
        }
    }

    /// A background with nothing on it yet.
    pub(crate) fn ground(self, hue: Hue) -> Style {
        match self.color(hue) {
            Some(color) => self.fg(Hue::Text).bg(color),
            None => Style::new(),
        }
    }

    /// Text on a background of a loud color. Without colors it is reversed.
    pub(crate) fn filled(self, hue: Hue) -> Style {
        match self.color(hue) {
            Some(color) => self.fg(Hue::Ink).bg(color),
            None => Style::new().add_modifier(Modifier::REVERSED),
        }
    }

    /// Text that is selected with the mouse. Without colors it is reversed, and
    /// underlined, because what it is on can be reversed already.
    pub(crate) fn selected(self) -> Style {
        match self.palette {
            Some(_) => self.filled(Hue::Blue),
            None => self.filled(Hue::Blue).add_modifier(Modifier::UNDERLINED),
        }
    }

    /// Moves the colors of a cell towards the ground, so that `kept` percent of
    /// them stay, as behind an open task.
    pub(crate) fn fade(self, cell: &mut Cell, kept: u32) {
        let Some(palette) = self.palette else {
            cell.modifier = Modifier::DIM;
            return;
        };
        let ground = palette[Hue::Ground as usize];
        let mix = |color: Color| {
            let Color::Rgb(red, green, blue) = color else {
                return color;
            };
            let one = |part: u8, shift: u32| {
                let ground = (ground >> shift) & 0xff;
                let mixed = (u32::from(part) * kept + ground * (100 - kept) + 50) / 100;
                u8::try_from(mixed).unwrap_or(u8::MAX)
            };
            Color::Rgb(one(red, 16), one(green, 8), one(blue, 0))
        };
        (cell.fg, cell.bg) = (mix(cell.fg), mix(cell.bg));
    }

    /// Turns the colors of `cells` into those that the terminal has.
    pub(crate) fn fit(self, cells: &mut [Cell]) {
        if self.depth == Depth::Exact {
            return;
        }
        // Most cells look like the one before.
        let mut last = [(Color::Reset, Color::Reset); 2];
        for cell in cells {
            for (color, (from, to)) in [&mut cell.fg, &mut cell.bg].into_iter().zip(&mut last) {
                if color != from {
                    (*from, *to) = (*color, nearest(*color));
                }
                *color = *to;
            }
        }
    }
}

/// The nearest of the 240 fixed colors of a terminal with 256 colors. The first 16
/// are not fixed: a theme of the terminal can change them.
fn nearest(color: Color) -> Color {
    let Color::Rgb(red, green, blue) = color else {
        return color;
    };
    let distance = |index: &u8| {
        let parts = fixed(*index).into_iter().zip([red, green, blue]);
        parts
            .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
            .sum::<u32>()
    };
    (16..=255)
        .min_by_key(distance)
        .map_or(color, Color::Indexed)
}

/// The red, green, and blue of a fixed color: a cube of 6 levels, and 24 grays.
fn fixed(index: u8) -> [u8; 3] {
    let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
    if index >= 232 {
        return [8 + 10 * (index - 232); 3];
    }
    let at = index.saturating_sub(16);
    [level(at / 36), level(at / 6 % 6), level(at % 6)]
}

#[cfg(test)]
impl Theme {
    /// The name of a color of this theme, or its value if it has none.
    pub(crate) fn name(self, color: Color) -> String {
        let palette = self.palette.into_iter().flatten();
        let known = palette.zip(Hue::ALL);
        match color {
            Color::Indexed(index) => index.to_string(),
            Color::Rgb(red, green, blue) => {
                let value = u32::from_be_bytes([0, red, green, blue]);
                let found = known.into_iter().find(|(other, _)| **other == value);
                found.map_or_else(
                    || format!("#{value:06x}"),
                    |(_, hue)| format!("{hue:?}").to_lowercase(),
                )
            }
            other => format!("{other:?}").to_lowercase(),
        }
    }
}

#[cfg(test)]
impl Hue {
    const ALL: [Self; 17] = [
        Self::Ground,
        Self::Panel,
        Self::Surface,
        Self::Hover,
        Self::Text,
        Self::Dim,
        Self::Line,
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Cyan,
        Self::Mauve,
        Self::Ink,
        Self::Added,
        Self::Removed,
        Self::Note,
    ];
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use ratatui::style::Color;
    use terminal_colorsaurus::ThemeMode;

    use super::{DARK, Depth, Hue, LIGHT, Scheme, nearest};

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
}
