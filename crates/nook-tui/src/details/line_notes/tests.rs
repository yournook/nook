use nook_protocol::line_note::{LineNote, Side};

use super::{name_of, notes};
use crate::details::item::Show;
use crate::fixtures::*;
use crate::theme::Scheme;

const SPEC: &str = "docs/spec/auth.md";

#[test]
fn the_open_notes_are_first_and_one_without_its_line_says_where_it_was() {
    let settled = LineNote {
        is_settled: true,
        ..line_note(1, (SPEC, 2, Side::New), "Settled")
    };
    let gone = LineNote {
        is_gone: true,
        ..line_note(2, (SPEC, 9, Side::New), "Gone")
    };
    let open = line_note(3, (SPEC, 20, Side::New), "Open");
    let (_, results) = the_spec_twice(vec![settled, gone, open]);
    let section = notes(&results.details).unwrap();
    assert!(section.title.ends_with('2'), "{}", section.title);
    let said: Vec<_> = { section.items.iter() }
        .map(|item| (item.text.as_str(), item.right.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            ("Gone", "the line is gone"),
            ("Open", ""),
            ("Settled", "settled")
        ]
    );
    let Show::Text(text) = &section.items[0].show else {
        panic!("its line is not in the changes");
    };
    assert!(
        text.contains("It was written on this line:\n\nAfter 10"),
        "{text}"
    );
    assert!(section.items[1].place.is_some());
    assert!(section.items[0].place.is_none());

    let (_, none) = the_spec_twice(Vec::new());
    assert!(notes(&none.details).is_none());
}

#[test]
fn a_removed_line_is_named_as_one() {
    let place = |side| line_note(1, (SPEC, 20, side), "").place;
    assert_eq!(name_of(&place(Side::New)), "docs/spec/auth.md:20");
    assert_eq!(name_of(&place(Side::Old)), "docs/spec/auth.md:20, removed");
}

#[test]
fn a_note_is_below_its_line_only_if_it_is_open_and_about_the_shown_commits() {
    let note = |text: &str| line_note(1, (SPEC, 20, Side::New), text);
    let shows = |note: LineNote| {
        let mut app = review(Scheme::Plain, (120, 34), vec![note]);
        press_keys(&mut app, "g");
        app.settle_details();
        answer(&mut app, &text_like_the_design);
        text(&render(&mut app, 120, 34)).contains("as in the contract")
    };
    let open = note("as in the contract");
    assert!(shows(open.clone()));
    let on_old = line_note(1, (SPEC, 20, Side::Old), "as in the contract");
    assert!(shows(on_old));
    for hidden in [
        LineNote {
            is_settled: true,
            ..open.clone()
        },
        LineNote {
            is_gone: true,
            ..open.clone()
        },
        LineNote {
            commit: "f00d".to_owned(),
            ..open.clone()
        },
        line_note(
            1,
            ("docs/spec/mail.md", 20, Side::New),
            "as in the contract",
        ),
    ] {
        assert!(!shows(hidden.clone()), "{hidden:?}");
    }
}
