//! Lines of text in the few forms that the app has.

use std::ops::Range;

use gpui::{
    Div, FontWeight, HighlightStyle, Hsla, Pixels, SharedString, Styled as _, StyledText, div,
    prelude::*, px,
};

use super::fonts;

/// One line that ends with `…` where there is no room.
#[must_use]
pub fn line(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    words(text, size, color).truncate()
}

/// As many lines as it needs.
#[must_use]
pub fn words(text: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    empty(size, color).child(text.into())
}

/// As [`words`], for what nook itself says: what stands between two \` is a command or a name, and
/// looks like one instead. Not for the words of anybody else, which are shown as they are.
#[must_use]
pub fn told(text: &str, size: f32, color: Hsla) -> Div {
    let (text, code) = code_in(text);
    let styles = { code.iter().cloned() }.map(|range| (range, HighlightStyle::default()));
    let text = StyledText::new(text)
        // Only a whole run can have another font.
        .with_highlights(styles.collect::<Vec<_>>())
        .with_font_family_overrides(code.into_iter().map(|range| (range, fonts::MONO.into())));
    empty(size, color).child(text)
}

/// The text without the marks, and where the code is in it. A mark without a second one stays.
fn code_in(text: &str) -> (String, Vec<Range<usize>>) {
    let (mut said, mut code) = (String::new(), Vec::new());
    let mut rest = text;
    while let Some((before, (inside, after))) =
        { rest.split_once('`') }.and_then(|(before, it)| Some((before, it.split_once('`')?)))
    {
        said.push_str(before);
        let start = said.len();
        said.push_str(inside);
        code.push(start..said.len());
        rest = after;
    }
    said.push_str(rest);
    (said, code)
}

fn empty(size: f32, color: Hsla) -> Div {
    div()
        .min_w_0()
        .font(fonts::sans(FontWeight::NORMAL))
        .text_size(px(size))
        .line_height(line_height(size))
        .text_color(color)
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

#[cfg(test)]
mod tests {
    use super::code_in;

    #[test]
    fn what_stands_between_two_marks_is_code() {
        for (text, said, code) in [
            ("Nothing", "Nothing", vec![]),
            ("Run `a b` or `ö`.", "Run a b or ö.", vec!["a b", "ö"]),
            ("`a` and one ` more", "a and one ` more", vec!["a"]),
        ] {
            let (without, ranges) = code_in(text);
            assert_eq!(without, said);
            let found: Vec<_> = ranges.into_iter().map(|range| &without[range]).collect();
            assert_eq!(found, code, "{text}");
        }
    }
}
