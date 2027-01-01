//! Lines of text in the few forms that the app has.

use gpui::{Div, FontWeight, Hsla, Pixels, SharedString, Styled as _, div, prelude::*, px};

use super::fonts;

/// One line that ends with `…` where there is no room.
#[must_use]
pub fn line(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    words(text, size, color).truncate()
}

/// As many lines as it needs.
#[must_use]
pub fn words(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    div()
        .min_w_0()
        .font(fonts::sans(FontWeight::NORMAL))
        .text_size(px(size))
        .line_height(line_height(size))
        .text_color(color)
        .child(text.into())
}

#[must_use]
pub fn strong(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    words(text, size, color).font(fonts::sans(FontWeight::SEMIBOLD))
}

#[must_use]
pub fn medium(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    words(text, size, color).font(fonts::sans(FontWeight::MEDIUM))
}

/// For numbers, paths, and what a machine says.
#[must_use]
pub fn mono(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    words(text, size, color).font(fonts::mono(FontWeight::NORMAL)).whitespace_nowrap()
}

fn line_height(size: f32) -> Pixels {
    px((size * 1.45).round())
}
