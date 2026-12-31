use super::{CUT, LIMIT, Parts, shortened};
use crate::records::prompt::LONGEST_TEXT;

fn between(parts: &[(&'static str, &str, bool)]) -> String {
    let mut all = Parts::default();
    for (heading, body, is_asked) in parts {
        if *is_asked {
            all.ask(heading, *body);
        } else {
            all.tell(heading, *body);
        }
    }
    all.between("Hello.\n", "\nBye.")
}

#[test]
fn what_has_room_is_told_as_it_is() {
    let text = between(&[("A", "one\n\n", false), ("B", " two ", true)]);
    assert_eq!(text, "Hello.\n\n## A\n\none\n\n## B\n\n two\n\nBye.");
}

#[test]
fn a_part_of_nook_is_cut_only_if_it_has_no_room() {
    // What is around the text of the only part.
    let around = between(&[("A", "", false)]).len();
    let whole = "a".repeat(LIMIT - around);
    let text = between(&[("A", &whole, false)]);
    assert_eq!(text.len(), LIMIT);
    assert!(!text.contains(CUT));
    let text = between(&[("A", &format!("{whole}a"), false)]);
    assert_eq!(text.len(), LIMIT);
    assert!(text.ends_with(&format!("a{CUT}\n\nBye.")));
}

#[test]
fn parts_of_nook_share_what_the_user_leaves_and_theirs_are_whole() {
    let long = "é".repeat(LIMIT);
    let asked = "a".repeat(LONGEST_TEXT);
    let text = between(&[
        ("Short", "b", false),
        ("Asked", &asked, true),
        ("Long", &long, false),
        ("Longer", &long, false),
        ("Last", "c", false),
    ]);
    assert!(text.contains(&format!("\n## Asked\n\n{asked}\n")));
    assert!(text.contains("\n## Short\n\nb\n") && text.contains("\n## Last\n\nc\n"));
    assert_eq!(text.matches(CUT).count(), 2);
    // Nothing is lost but halves of a letter.
    assert!((LIMIT - 4..=LIMIT).contains(&text.len()), "{}", text.len());
}

#[test]
fn a_part_that_has_no_room_at_all_says_so() {
    assert_eq!(shortened("a".repeat(100), 3), CUT);
    assert_eq!(shortened("abc".to_owned(), 3), "abc");
    let asked = "a".repeat(LIMIT);
    let text = between(&[("A", "b", false), ("B", &asked, true)]);
    assert!(
        text.contains(&format!("\n## A\n\n{CUT}\n")),
        "{}",
        &text[..99]
    );
    assert!(text.contains(&asked));
}
