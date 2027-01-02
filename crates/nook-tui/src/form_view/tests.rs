use super::{chips, values_at};
use crate::fixtures::*;
use crate::motion::Motion;
use crate::parts::Look;
use crate::theme::{Depth, Scheme, Theme};
use crate::ui::Does;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

const NAMES: [&str; 7] = ["one", "two", "three", "four", "five", "six", "seven"];

fn row(width: u16, at: Option<usize>) -> String {
    let area = Rect::new(0, 0, width, 1);
    let mut buffer = Buffer::empty(area);
    let look = Look {
        theme: Theme::new(Scheme::Dark, Depth::Exact),
        pointer: None,
        motion: Motion {
            now: now(),
            is_on: false,
        },
        has_hints: true,
    };
    draw_in(&mut buffer, look, |ui| {
        chips(ui, area, &NAMES, at, |index| {
            Does::Agent(NAMES[index].to_owned())
        });
    });
    let cells = buffer.content.iter().map(ratatui::buffer::Cell::symbol);
    cells.collect::<String>().trim_end().to_owned()
}

#[test]
fn a_row_of_names_says_at_each_end_how_many_it_leaves_out() {
    for (width, at, said) in [
        (
            48,
            Some(0),
            " one   two   three   four   five   six   seven",
        ),
        (30, None, " one   two   three   four   +3"),
        (30, Some(0), " one   two   three   four   +3"),
        (30, Some(6), "+3  four   five   six   seven"),
        (20, Some(3), "+2  three   four  +3"),
        (13, Some(3), "+3  four   +3"),
        // Without room for a mark beside the chosen name, the mark goes.
        (9, Some(2), " three"),
        (10, Some(3), "+3  four"),
    ] {
        assert_eq!(row(width, at).trim_end(), said, "{width} {at:?}");
    }
}

#[test]
fn every_name_can_be_reached_and_the_marks_count_the_others() {
    for width in 7..50 {
        for (at, name) in NAMES.iter().enumerate() {
            let said = row(width, Some(at));
            let words: Vec<&str> = said.split_whitespace().collect();
            assert!(words.contains(name), "{width} {name}: {said}");
            // From here on, there is room for both marks beside every name.
            if width >= 13 {
                let count = |word: &&str| word.strip_prefix('+').map_or(1, |n| n.parse().unwrap());
                let all: usize = words.iter().map(count).sum();
                assert_eq!(all, NAMES.len(), "{width} {name}: {said}");
            }
        }
    }
}

#[test]
fn values_begin_behind_the_longest_name_and_not_before_their_place() {
    assert_eq!(values_at(8, &["Agent", "In"]), 8);
    assert_eq!(values_at(8, &["Agent", "Berechtigung"]), 13);
    assert_eq!(values_at(0, &["検索"]), 5);
}
