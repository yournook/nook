//! Writing text into the buffer of a frame, clipped to an area.

use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, Cell, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;

use crate::text;
use crate::theme::Theme;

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

/// Empties `cell` for something in `style`. The background stays, unless `style` has one.
fn empty(cell: &mut Cell, style: Style) {
    let ground = cell.bg;
    cell.reset();
    cell.set_bg(ground).set_style(style);
}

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
    /// far as it lies inside the clip. The background stays, unless `style` has
    /// one. Returns the columns that it took.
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
            for at in column..end {
                empty(&mut self.buffer[(at, y)], style);
            }
            let cell = &mut self.buffer[(column, y)];
            cell.set_symbol(grapheme);
            // Ratatui measures some clusters wider, and would not draw the cell
            // after them.
            if let Some(width) = NonZeroU16::new(width) {
                cell.set_diff_option(CellDiffOption::ForcedWidth(width));
            }
            column = end;
        }
        column.saturating_sub(x)
    }

    /// Underlines what is in `area`, and makes it bold if `is_bold`. Returns the part of
    /// `area` that can be drawn on.
    pub(crate) fn underline(&mut self, area: Rect, is_bold: bool) -> Rect {
        let area = self.clip.intersection(area);
        for position in area.positions() {
            let modifier = &mut self.buffer[position].modifier;
            modifier.insert(Modifier::UNDERLINED);
            if is_bold {
                modifier.insert(Modifier::BOLD);
            }
        }
        area
    }

    /// Writes `symbol`, which is one column wide, into `count` cells from (`x`, `y`) on. Most
    /// cells of a drawing are written here, so the symbol is not measured for each.
    pub(crate) fn repeat(&mut self, x: u16, y: u16, symbol: &str, count: u16, style: Style) {
        let row = self.clip.intersection(Rect::new(x, y, count, 1));
        if row.is_empty() {
            return;
        }
        for column in row.left()..row.right() {
            let cell = &mut self.buffer[(column, y)];
            empty(cell, style);
            cell.set_symbol(symbol)
                .set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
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

    /// Fades everything that was drawn, so that `kept` percent of the colors stay.
    pub(crate) fn fade(&mut self, theme: Theme, kept: u32) {
        for position in self.clip.positions() {
            theme.fade(&mut self.buffer[position], kept);
        }
    }

    /// Whether a cell shows `symbol`.
    pub(crate) fn shows(&self, symbol: &str) -> bool {
        let mut positions = self.clip.positions();
        positions.any(|position| self.buffer[position].symbol() == symbol)
    }

    /// Leaves only colors that the terminal has. Nothing can be drawn after it.
    pub(crate) fn fit(self, theme: Theme) {
        theme.fit(&mut self.buffer.content);
    }

    /// Empties `area`, with the characters that reach into it from the left, and
    /// gives it a background.
    pub(crate) fn fill(&mut self, area: Rect, ground: Style) {
        let area = self.clip.intersection(area);
        if area.is_empty() {
            return;
        }
        for y in area.top()..area.bottom() {
            for back in 1..=3.min(area.x) {
                let cell = &mut self.buffer[(area.x - back, y)];
                if text::width(cell.symbol()) > usize::from(back) {
                    cell.set_symbol(" ").set_diff_option(CellDiffOption::None);
                }
            }
            self.repeat(area.x, y, " ", area.width, ground);
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Style};

    use super::Canvas;

    #[test]
    fn a_repeated_symbol_is_drawn_like_a_text_of_it_and_only_inside_the_clip() {
        let style = Style::new().fg(Color::Red);
        let drawn = |draw: &dyn Fn(&mut Canvas<'_>) -> u16| {
            let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 5));
            let mut canvas = Canvas::new(&mut buffer);
            canvas.put(0, 2, "検索結果", Style::new().bg(Color::Blue));
            draw(&mut canvas.within(Rect::new(2, 1, 4, 3)));
            buffer
        };
        let nothing = drawn(&|_| 0);
        for y in 0..5 {
            for x in 0..8 {
                for count in 0..8 {
                    let line = "─".repeat(count.into());
                    let repeated = drawn(&|canvas| {
                        canvas.repeat(x, y, "─", count, style);
                        count
                    });
                    let put = drawn(&|canvas| canvas.put(x, y, &line, style));
                    assert_eq!(repeated, put, "{count} from ({x}, {y}) on");
                    let is_inside = (1..4).contains(&y) && x < 6 && x + count > 2 && count > 0;
                    assert_eq!(repeated != nothing, is_inside, "{count} from ({x}, {y}) on");
                }
            }
        }
    }
}
