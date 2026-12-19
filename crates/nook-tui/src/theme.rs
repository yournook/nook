//! The colors of the board, by name.
//!
//! Every color is from the fixed 256-color palette, so that no detection of
//! true color is needed and every terminal that has colors shows them. The
//! plain theme uses no color at all, only bold, dim and reversed text.

use std::ffi::OsStr;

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
    /// The scheme for this environment. With `NO_COLOR` set and not empty, or
    /// `TERM=dumb`, it is [`Scheme::Plain`] and the terminal is not asked.
    /// Otherwise the terminal is asked for its background, and a terminal that
    /// does not answer gets the dark scheme.
    pub(crate) fn detect(no_color: Option<&OsStr>, term: Option<&OsStr>) -> Self {
        Self::choose(no_color, term, || {
            terminal_colorsaurus::theme_mode(QueryOptions::default()).ok()
        })
    }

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

/// The styles that the board draws with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Theme {
    /// Text that is not set apart.
    pub(crate) normal: Style,
    /// Something that waits for the user.
    pub(crate) waits: Style,
    /// Something that did not work.
    pub(crate) bad: Style,
    /// Something that is done.
    pub(crate) good: Style,
    /// Something that is going on.
    pub(crate) busy: Style,
    /// Text that matters less: numbers, ages, hints.
    pub(crate) dim: Style,
    /// The border of a card that is not chosen.
    pub(crate) border: Style,
    /// The title of the chosen card.
    pub(crate) chosen: Style,
    /// The bar before the chosen row of the list.
    pub(crate) bar: Style,
}

impl Theme {
    pub(crate) fn new(scheme: Scheme) -> Self {
        let color = |index: u8| Style::new().fg(Color::Indexed(index));
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let normal = Style::new();
        match scheme {
            Scheme::Dark => Self {
                normal,
                waits: color(220),
                bad: color(203),
                good: color(77),
                busy: color(75),
                dim: color(245),
                border: color(240),
                chosen: bold,
                bar: color(220),
            },
            Scheme::Light => Self {
                normal,
                waits: color(130),
                bad: color(160),
                good: color(28),
                busy: color(25),
                dim: color(243),
                border: color(250),
                chosen: bold,
                bar: color(130),
            },
            Scheme::Plain => Self {
                normal,
                waits: bold,
                bad: bold,
                good: normal,
                busy: normal,
                dim: Style::new().add_modifier(Modifier::DIM),
                border: Style::new().add_modifier(Modifier::DIM),
                chosen: bold,
                bar: Style::new().add_modifier(Modifier::REVERSED),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use terminal_colorsaurus::ThemeMode;

    use super::Scheme;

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
}
