//! Writing text into the buffer of a frame, clipped to an area.

use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use crate::text;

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
}
