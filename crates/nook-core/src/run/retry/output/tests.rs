use super::{FailedGate, FailedGates, LEFT_OUT, Output, TOTAL_LIMIT, end_of_quote, share};

fn gate(name: &str, outputs: &[&str]) -> FailedGate {
    let outputs = ["output", "error output"].into_iter().zip(outputs);
    let outputs = outputs.map(|(name, text)| Output {
        name,
        quoted: crate::records::conversation::quote(text),
        is_cut: false,
    });
    FailedGate {
        line: format!("- {name}"),
        outputs: outputs.collect(),
    }
}

#[test]
fn what_one_does_not_need_goes_to_the_others() {
    for (wants, room, shares) in [
        (&[][..], 10, &[][..]),
        (&[5], 10, &[5]),
        (&[50], 10, &[10]),
        (&[50, 1, 50], 21, &[10, 1, 10]),
        (&[4, 50, 6], 30, &[4, 20, 6]),
        (&[50, 50], 0, &[0, 0]),
        (&[10, 20], 30, &[10, 20]),
    ] {
        assert_eq!(share(wants, room), shares, "{wants:?} in {room}");
    }
}

#[test]
fn the_end_of_a_quote_fits_and_each_line_of_it_is_marked() {
    let quoted = "> one\n>\n> three";
    for (room, end) in [
        (15, quoted),
        (14, "> ne\n>\n> three"),
        (13, "> e\n>\n> three"),
        (12, ">\n> three"),
        (9, ">\n> three"),
        (8, "> three"),
        (7, "> three"),
        (6, "> hree"),
        (3, "> e"),
        (2, ""),
        (0, ""),
    ] {
        assert_eq!(end_of_quote(quoted, room), end, "{room}");
    }
    // A character has three bytes here.
    assert_eq!(end_of_quote("> ああ", 7), "> あ");
}

#[test]
fn everything_is_there_as_long_as_it_fits() {
    let gates = FailedGates(vec![gate("a", &["one", "two"]), gate("b", &[])]);
    let whole = "- a\n\nIts output:\n\n> one\n\nIts error output:\n\n> two\n\n- b";
    assert_eq!(gates.text(whole.len()), whole);

    let less = gates.text(whole.len() - 1);
    assert_eq!(less, format!("- a\n\n- b{LEFT_OUT}"));
}

#[test]
fn a_gate_that_prints_a_lot_leaves_room_for_the_others() {
    let long = "x\n".repeat(TOTAL_LIMIT);
    let gates = FailedGates(vec![
        gate("a", &[&long, "short"]),
        gate("b", &["found it"]),
        gate("c", &[&long, &long]),
    ]);

    let text = gates.text(usize::MAX);

    assert!(
        text.contains("Its error output:\n\n> short\n\n- b"),
        "{text}"
    );
    assert!(text.contains("- b\n\nIts output:\n\n> found it\n\n- c"));
    assert_eq!(text.matches("The end of its output:\n\n> x\n").count(), 2);
    assert_eq!(
        text.matches("The end of its error output:\n\n> x\n")
            .count(),
        1
    );
    assert!(text.ends_with(LEFT_OUT));
    let names = "- a\n\n- b\n\n- c".len();
    let used = text.len() - names;
    assert!((TOTAL_LIMIT - 20..=TOTAL_LIMIT).contains(&used), "{used}");
    // The two long gates have the same.
    let of_a = text.find("\n\n- b").unwrap();
    let of_c = text.len() - LEFT_OUT.len() - text.find("- c").unwrap();
    assert!(of_a.abs_diff(of_c) < 20, "{of_a} {of_c}");
}

#[test]
fn every_gate_is_named_also_without_any_room() {
    let gates = FailedGates(vec![gate("a", &["one"]), gate("b", &["two"])]);
    for room in [0, 8, 9] {
        assert_eq!(gates.text(room), format!("- a\n\n- b{LEFT_OUT}"));
    }
}
