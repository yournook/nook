//! Text that is laid out in rows, with the place of every character in it.

use std::ops::Range;

use gpui::{
    App, Bounds, Pixels, Point, SharedString, TextAlign, TextRun, Window, WrappedLine, point, px,
    size,
};

struct Row {
    line: usize,
    text: Range<usize>,
}

pub struct Block {
    lines: Vec<(usize, WrappedLine)>,
    rows: Vec<Row>,
    row_height: Pixels,
    len: usize,
}

impl Block {
    #[must_use]
    pub fn shape(
        text: &SharedString,
        runs: &[TextRun],
        font_size: Pixels,
        row_height: Pixels,
        width: Option<Pixels>,
        window: &Window,
    ) -> Self {
        let shaped = window
            .text_system()
            .shape_text(text.clone(), font_size, runs, width, None)
            .unwrap_or_default();
        let mut lines = Vec::with_capacity(shaped.len());
        let mut rows = Vec::with_capacity(shaped.len());
        let mut start = 0;
        for line in shaped {
            let mut row_start = start;
            for boundary in line.wrap_boundaries() {
                let end = start + line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index;
                rows.push(Row {
                    line: lines.len(),
                    text: row_start..end,
                });
                row_start = end;
            }
            let end = start + line.len();
            rows.push(Row {
                line: lines.len(),
                text: row_start..end,
            });
            lines.push((start, line));
            start = end + 1;
        }
        Self {
            lines,
            rows,
            row_height,
            len: text.len(),
        }
    }

    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "no text has that many rows")]
    pub fn height(&self) -> Pixels {
        self.row_height * self.rows.len().max(1) as f32
    }

    #[must_use]
    pub fn width(&self) -> Pixels {
        self.rows
            .iter()
            .map(|row| self.x(row, row.text.end))
            .fold(px(0.), Pixels::max)
    }

    /// The character boundary nearest to a point, which may lie outside.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a float is saturated when it becomes an integer"
    )]
    pub fn offset_at(&self, at: Point<Pixels>) -> usize {
        if at.y < px(0.) {
            return 0;
        }
        let Some(row) = self.rows.get((at.y / self.row_height) as usize) else {
            return self.len;
        };
        let (start, line) = &self.lines[row.line];
        let x = at.x.max(px(0.)) + line.unwrapped_layout.x_for_index(row.text.start - start);
        let offset = start + line.unwrapped_layout.closest_index_for_x(x);
        offset.clamp(row.text.start, row.text.end)
    }

    /// The top of the cursor in front of `offset`.
    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "no text has that many rows")]
    pub fn place(&self, offset: usize) -> Point<Pixels> {
        let Some(at) = self.rows.iter().rposition(|row| row.text.start <= offset) else {
            return Point::default();
        };
        point(self.x(&self.rows[at], offset), self.row_height * at as f32)
    }

    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "no text has that many rows")]
    pub fn rectangles(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let mut found = Vec::new();
        for (at, row) in self.rows.iter().enumerate() {
            if row.text.start >= range.end {
                break;
            }
            if row.text.end < range.start {
                continue;
            }
            let left = self.x(row, range.start.max(row.text.start));
            let mut right = self.x(row, range.end.min(row.text.end));
            let ends_line = self
                .rows
                .get(at + 1)
                .is_none_or(|next| next.line != row.line);
            if ends_line && range.end > row.text.end {
                // The end of the line is selected too, which an empty line could not show.
                right += px(5.);
            }
            if right > left {
                found.push(Bounds::new(
                    point(left, self.row_height * at as f32),
                    size(right - left, self.row_height),
                ));
            }
        }
        found
    }

    pub fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let mut top = origin;
        for (_, line) in &self.lines {
            let rows = line.wrap_boundaries().len() + 1;
            let painted = line
                .paint_background(top, self.row_height, TextAlign::Left, None, window, cx)
                .and_then(|()| line.paint(top, self.row_height, TextAlign::Left, None, window, cx));
            if painted.is_err() {
                return;
            }
            #[expect(clippy::cast_precision_loss, reason = "no text has that many rows")]
            {
                top.y += self.row_height * rows as f32;
            }
        }
    }

    fn x(&self, row: &Row, offset: usize) -> Pixels {
        let (start, line) = &self.lines[row.line];
        let layout = &line.unwrapped_layout;
        layout.x_for_index(offset.min(row.text.end) - start)
            - layout.x_for_index(row.text.start - start)
    }
}
