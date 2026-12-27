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
