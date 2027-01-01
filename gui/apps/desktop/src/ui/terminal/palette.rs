//! The colours of a terminal. The first 16 are those of the app, so that they fit its ground.

use gpui::{Hsla, Rgba, rgb};
use vt100::Color;

use crate::ui::theme::Theme;

/// What text needs at least to be read on its ground.
const CONTRAST: f32 = 3.;

/// `None` is the usual one.
#[must_use]
pub fn color(color: Color, theme: &Theme) -> Option<Hsla> {
    Some(match color {
        Color::Default => return None,
        Color::Idx(index) => indexed(index, theme),
        Color::Rgb(red, green, blue) => of(red, green, blue),
    })
}

fn indexed(index: u8, theme: &Theme) -> Hsla {
    match index {
        0 => of(0x1a, 0x1a, 0x1a),
        1 | 9 => theme.red,
        2 | 10 => theme.green,
        3 | 11 => theme.yellow,
        4 | 12 => theme.blue,
        5 | 13 => theme.mauve,
        6 | 14 => theme.cyan,
        7 => of(0xd2, 0xd2, 0xd2),
        8 => theme.dim,
        15 => of(0xff, 0xff, 0xff),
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

fn of(red: u8, green: u8, blue: u8) -> Hsla {
    rgb(u32::from_be_bytes([0, red, green, blue])).into()
}

/// The same colour, as much darker or lighter as it takes to read it. A program does not know which
/// ground it writes on.
#[must_use]
pub fn readable(ink: Hsla, ground: Hsla) -> Hsla {
    let under = luminance(ground);
    let contrast = |ink: Hsla| {
        let over = luminance(ink);
        (over.max(under) + 0.05) / (over.min(under) + 0.05)
    };
    let step = if under > 0.18 { -0.05 } else { 0.05 };
    let mut ink = ink;
    while contrast(ink) < CONTRAST && (0. ..=1.).contains(&(ink.l + step)) {
        ink.l += step;
    }
    ink
}

fn luminance(color: Hsla) -> f32 {
    let Rgba { r, g, b, .. } = color.to_rgb();
    let part = |it: f32| {
        if it <= 0.040_45 {
            it / 12.92
        } else {
            ((it + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
}

#[cfg(test)]
mod tests {
    use vt100::Color;

    use super::{color, luminance, of, readable};
    use crate::ui::theme::Theme;

    #[test]
    fn a_program_that_expects_another_ground_can_be_read() {
        let light = Theme::light();
        let white = color(Color::Idx(15), &light).expect("a colour");
        assert!(luminance(readable(white, light.card)) < 0.3);
        let dark = Theme::dark();
        assert!(luminance(readable(of(0, 0, 0), dark.card)) > 0.1);
        // What can be read stays as it is.
        assert_eq!(readable(light.red, light.card), light.red);
        assert_eq!(readable(white, dark.card), white);
    }

    #[test]
    fn the_cube_and_the_greys_are_those_of_an_xterm() {
        let light = Theme::light();
        assert_eq!(color(Color::Idx(16), &light), Some(of(0, 0, 0)));
        assert_eq!(color(Color::Idx(208), &light), Some(of(255, 135, 0)));
        assert_eq!(color(Color::Idx(255), &light), Some(of(238, 238, 238)));
    }
}
