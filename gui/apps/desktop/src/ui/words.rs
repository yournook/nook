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
    in_words(text.into(), size, color)
}

/// As [`words`], for a text with parts that look different.
#[must_use]
pub fn in_words(text: impl IntoElement, size: f32, color: Hsla) -> Div {
    div()
        .min_w_0()
        .font(fonts::sans(FontWeight::NORMAL))
        .text_size(px(size))
        .line_height(line_height(size))
        .text_color(color)
        .child(text)
}

#[must_use]
pub fn strong(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    words(text, size, color).font(fonts::sans(FontWeight::SEMIBOLD))
}

/// The font for Japanese has no weight between 400 and 700, and looks thin with the first of them
/// beside Latin characters of 500. From 600 on, it takes the other one.
#[must_use]
pub fn medium(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    let text = text.into();
    let is_japanese = text
        .chars()
        .any(|char| ('\u{3000}'..='\u{9fff}').contains(&char));
    let weight = if is_japanese {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::MEDIUM
    };
    words(text, size, color).font(fonts::sans(weight))
}

/// For numbers, paths, and what a machine says.
#[must_use]
pub fn mono(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    words(text, size, color)
        .font(fonts::mono(FontWeight::NORMAL))
        .whitespace_nowrap()
}

fn line_height(size: f32) -> Pixels {
    px((size * 1.45).round())
}
