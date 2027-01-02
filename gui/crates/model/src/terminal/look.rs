//! What a row looks like: pieces of text with the colours that they end up with. The first 16
//! colours are those of the app, so that they fit its ground.

use nook_protocol::text::is_invisible;
use vt100::{Cell, Color, Screen};

/// What text needs at least to be read on its ground.
const CONTRAST: f32 = 3.;

/// As in `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u32);

/// Those of the app, in its light or its dark look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub ground: Rgb,
    pub body: Rgb,
    pub dim: Rgb,
    pub red: Rgb,
    pub green: Rgb,
    pub yellow: Rgb,
    pub blue: Rgb,
    pub mauve: Rgb,
    pub cyan: Rgb,
}

/// Without the blank cells that have nothing to be drawn.
pub type Row = Vec<Run>;

/// Characters beside each other that look the same. Each is as wide as one cell, or the run has
/// only one of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub column: u16,
    pub columns: u16,
    pub text: String,
    pub look: Look,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub ink: Rgb,
    /// `None` is the ground of the terminal.
    pub under: Option<Rgb>,
    pub is_bold: bool,
    /// Paler than its ink.
    pub is_dim: bool,
    pub is_underlined: bool,
}

pub(super) fn row(screen: &Screen, row: u16, colors: &Colors) -> Row {
    let mut runs: Row = Vec::new();
    // Most cells look like the one before, and a colour takes a while.
    let mut last: Option<(Written, Look)> = None;
    for column in 0..screen.size().1.get() {
        let Some(cell) = screen.cell(row, column) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let written = Written::of(cell);
        let look = match last {
            Some((before, look)) if before == written => look,
            _ => written.look(colors),
        };
        last = Some((written, look));
        let text = text_of(cell);
        let is_alone = |text: &str, columns: u16| columns > 1 || text.chars().nth(1).is_some();
        let columns = if cell.is_wide() { 2 } else { 1 };
        match runs.last_mut() {
            Some(run)
                if run.look == look
                    && run.column + run.columns == column
                    && !is_alone(&text, columns)
                    && usize::from(run.columns) == run.text.chars().count() =>
            {
                run.text.push_str(&text);
                run.columns += 1;
            }
            _ => runs.push(Run {
                column,
                columns,
                text,
                look,
            }),
        }
    }
    runs.retain(|run| {
        let is_blank = run.text.trim().is_empty();
        !is_blank || run.look.under.is_some() || run.look.is_underlined
    });
    runs
}

/// An empty cell is a space. Nothing is in it that hides or turns around what is beside it.
pub(super) fn text_of(cell: &Cell) -> String {
    let text = cell.contents();
    if text.is_ascii() && !text.is_empty() {
        return text.to_owned();
    }
    // The parts of an emoji are held together by some of them.
    let holds = |char| matches!(char, '\u{200d}' | '\u{fe0e}' | '\u{fe0f}');
    let shown = |char: &char| holds(*char) || !is_invisible(*char);
    let text: String = text.chars().filter(shown).collect();
    if text.chars().all(holds) {
        " ".to_owned()
    } else {
        text
    }
}

/// As the program wants it.
#[derive(Clone, Copy, PartialEq)]
#[expect(clippy::struct_excessive_bools, reason = "as a cell has them")]
struct Written {
    ink: Color,
    under: Color,
    is_inverse: bool,
    is_bold: bool,
    is_dim: bool,
    is_underlined: bool,
}

impl Written {
    fn of(cell: &Cell) -> Self {
        Self {
            ink: cell.fgcolor(),
            under: cell.bgcolor(),
            is_inverse: cell.inverse(),
            is_bold: cell.bold(),
            is_dim: cell.dim(),
            is_underlined: cell.underline(),
        }
    }

    fn look(self, colors: &Colors) -> Look {
        let mut ink = color(self.ink, colors);
        let mut under = color(self.under, colors);
        if self.is_inverse {
            (ink, under) = (
                Some(under.unwrap_or(colors.ground)),
                Some(ink.unwrap_or(colors.body)),
            );
        }
        let ground = under.unwrap_or(colors.ground);
        Look {
            ink: readable(ink.unwrap_or(colors.body), ground),
            under,
            is_bold: self.is_bold,
            is_dim: self.is_dim,
            is_underlined: self.is_underlined,
        }
    }
}

/// `None` is the usual one.
fn color(color: Color, colors: &Colors) -> Option<Rgb> {
    Some(match color {
        Color::Default => return None,
        Color::Idx(index) => indexed(index, colors),
        Color::Rgb(red, green, blue) => of(red, green, blue),
    })
}

fn of(red: u8, green: u8, blue: u8) -> Rgb {
    Rgb(u32::from_be_bytes([0, red, green, blue]))
}

fn indexed(index: u8, colors: &Colors) -> Rgb {
    match index {
        0 => Rgb(0x1a_1a_1a),
        1 | 9 => colors.red,
        2 | 10 => colors.green,
        3 | 11 => colors.yellow,
        4 | 12 => colors.blue,
        5 | 13 => colors.mauve,
        6 | 14 => colors.cyan,
        7 => Rgb(0xd2_d2_d2),
        8 => colors.dim,
        15 => Rgb(0xff_ff_ff),
        16..232 => {
            let part = |by: u8| match (index - 16) / by % 6 {
                0 => 0,
                step => 55 + 40 * step,
            };
            of(part(36), part(6), part(1))
        }
        232.. => {
            let grey = 8 + 10 * (index - 232);
            of(grey, grey, grey)
        }
    }
}

/// The same colour, as much darker or lighter as it takes to read it. A program does not know which
/// ground it writes on.
fn readable(ink: Rgb, ground: Rgb) -> Rgb {
    let under = luminance(ground);
    let contrast = |ink: Rgb| {
        let over = luminance(ink);
        (over.max(under) + 0.05) / (over.min(under) + 0.05)
    };
    // Towards white or towards black, and with so small steps that it stays the same colour.
    let (end, steps) = (if under > 0.18 { 0. } else { 1. }, 20);
    { 0..=steps }
        .map(|step| toward(ink, end, f32::from(u8::try_from(step).unwrap_or(20)) / 20.))
        .find(|ink| contrast(*ink) >= CONTRAST)
        .unwrap_or(ink)
}

fn parts(Rgb(color): Rgb) -> [f32; 3] {
    let [_, red, green, blue] = color.to_be_bytes();
    [red, green, blue].map(|part| f32::from(part) / 255.)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float is saturated when it becomes an integer"
)]
fn toward(color: Rgb, end: f32, share: f32) -> Rgb {
    let mixed = parts(color).map(|part| ((part + (end - part) * share) * 255.).round() as u8);
    of(mixed[0], mixed[1], mixed[2])
}

fn luminance(color: Rgb) -> f32 {
    let part = |it: f32| {
        if it <= 0.040_45 {
            it / 12.92
        } else {
            ((it + 0.055) / 1.055).powf(2.4)
        }
    };
    let [red, green, blue] = parts(color).map(part);
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const LIGHT: Colors = Colors {
        ground: Rgb(0xf5_f5_f5),
        body: Rgb(0x33_33_33),
        dim: Rgb(0x60_60_60),
        red: Rgb(0xc4_28_1c),
        green: Rgb(0x1c_73_37),
        yellow: Rgb(0xa8_52_00),
        blue: Rgb(0x1f_5f_bf),
        mauve: Rgb(0x7a_3f_9d),
        cyan: Rgb(0x0b_6e_78),
    };
    const DARK: Colors = Colors {
        ground: Rgb(0x12_12_12),
        body: Rgb(0xd2_d2_d2),
        ..LIGHT
    };

    #[test]
    fn a_program_that_expects_another_ground_can_be_read() {
        let white = Rgb(0xff_ff_ff);
        let on_light = readable(white, LIGHT.ground);
        assert!(luminance(on_light) < 0.3);
        assert!(luminance(readable(Rgb(0), DARK.ground)) > 0.1);
        // What can be read stays as it is.
        assert_eq!(readable(LIGHT.red, LIGHT.ground), LIGHT.red);
        assert_eq!(readable(white, DARK.ground), white);
    }

    #[test]
    fn the_cube_and_the_greys_are_those_of_an_xterm() {
        assert_eq!(indexed(16, &LIGHT), Rgb(0));
        assert_eq!(indexed(208, &LIGHT), Rgb(0xff_87_00));
        assert_eq!(indexed(255, &LIGHT), Rgb(0xee_ee_ee));
    }
}
