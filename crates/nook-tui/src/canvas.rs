//! Writing text into the buffer of a frame, clipped to an area.

use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;

use crate::text;

/// The corners and lines of a frame.
pub(crate) struct Border {
    pub(crate) top_left: &'static str,
    pub(crate) top_right: &'static str,
    pub(crate) bottom_left: &'static str,
    pub(crate) bottom_right: &'static str,
    pub(crate) horizontal: &'static str,
    pub(crate) vertical: &'static str,
}

pub(crate) const THIN: Border = Border {
    top_left: "╭",
    top_right: "╮",
    bottom_left: "╰",
    bottom_right: "╯",
    horizontal: "─",
    vertical: "│",
};

pub(crate) const THICK: Border = Border {
    top_left: "┏",
    top_right: "┓",
    bottom_left: "┗",
    bottom_right: "┛",
    horizontal: "━",
    vertical: "┃",
};

/// A buffer that can be written to only inside `clip`, which lies inside it.
/// Nothing that is drawn can reach outside, so no size of terminal can make a
/// drawing panic.
pub(crate) struct Canvas<'a> {
    buffer: &'a mut Buffer,
    clip: Rect,
}

impl<'a> Canvas<'a> {
    pub(crate) fn new(buffer: &'a mut Buffer) -> Self {
        let clip = buffer.area;
        Self { buffer, clip }
    }

    /// A canvas of the same buffer that is also clipped to `area`.
    pub(crate) fn within(&mut self, area: Rect) -> Canvas<'_> {
        Canvas {
            clip: self.clip.intersection(area),
            buffer: self.buffer,
        }
    }

    /// Writes `text`, which has no line break, from the cell (`x`, `y`) on, as
    /// far as it lies inside the clip. Returns the columns that it took.
    pub(crate) fn put(&mut self, x: u16, y: u16, text: &str, style: Style) -> u16 {
        if y < self.clip.top() || y >= self.clip.bottom() {
            return 0;
        }
        let mut column = x;
        for grapheme in text.graphemes(true) {
            let width = u16::try_from(text::width(grapheme)).unwrap_or(u16::MAX);
            if width == 0 {
                continue;
            }
            let end = column.saturating_add(width);
            if column < self.clip.left() || end > self.clip.right() {
                // A grapheme that is not whole inside is not drawn.
                if column >= self.clip.right() {
                    break;
                }
                column = end;
                continue;
            }
            let cell = &mut self.buffer[(column, y)];
            cell.reset();
            cell.set_symbol(grapheme).set_style(style);
            // Ratatui measures some clusters wider, and would not draw the cell
            // after them.
            if let Some(width) = NonZeroU16::new(width) {
                cell.set_diff_option(CellDiffOption::ForcedWidth(width));
            }
            for covered in column + 1..end {
                self.buffer[(covered, y)].reset();
            }
            column = end;
        }
        column.saturating_sub(x)
    }

    /// Writes `symbol` into `count` cells from (`x`, `y`) on.
    pub(crate) fn repeat(&mut self, x: u16, y: u16, symbol: &str, count: u16, style: Style) {
        for offset in 0..count {
            self.put(x.saturating_add(offset), y, symbol, style);
        }
    }

    /// Draws a frame along the edge of `area`.
    pub(crate) fn frame(&mut self, area: Rect, border: &Border, style: Style) {
        if area.width < 2 || area.height < 2 {
            return;
        }
        let (right, bottom) = (area.right() - 1, area.bottom() - 1);
        for (y, left_corner, right_corner) in [
            (area.y, border.top_left, border.top_right),
            (bottom, border.bottom_left, border.bottom_right),
        ] {
            self.put(area.x, y, left_corner, style);
            self.repeat(area.x + 1, y, border.horizontal, area.width - 2, style);
            self.put(right, y, right_corner, style);
        }
        for y in area.y + 1..bottom {
            self.put(area.x, y, border.vertical, style);
            self.put(right, y, border.vertical, style);
        }
    }

    /// Gives everything that was drawn in `area` one style.
    pub(crate) fn fade(&mut self, area: Rect, style: Style) {
        let area = self.clip.intersection(area);
        for position in area.positions() {
            let cell = &mut self.buffer[position];
            cell.modifier = Modifier::empty();
            cell.set_style(style);
        }
    }

    /// Empties `area`, with the characters that reach into it from the left.
    pub(crate) fn clear(&mut self, area: Rect) {
        let area = self.clip.intersection(area);
        for y in area.top()..area.bottom() {
            for back in 1..=3.min(area.x) {
                let cell = &mut self.buffer[(area.x - back, y)];
                if text::width(cell.symbol()) > usize::from(back) {
                    cell.reset();
                }
            }
            self.repeat(area.x, y, " ", area.width, Style::new());
        }
    }
}
