use crate::event::AgentNote;
use crate::event::samples::note;

#[test]
fn a_note_says_if_it_was_cut_or_is_a_guess() {
    let caveat = |is_cut, is_complete| {
        let note = AgentNote {
            is_cut,
            is_complete,
            ..note("a")
        };
        note.caveat().unwrap_or_default()
    };
    assert_eq!(caveat(false, true), "");
    for (is_cut, is_complete) in [(true, true), (false, false), (true, false)] {
        let said = caveat(is_cut, is_complete);
        assert_eq!(said.contains("cut here"), is_cut, "{said}");
        assert_eq!(said.contains("not marked"), !is_complete, "{said}");
    }
}

#[test]
fn one_line_stands_for_a_note() {
    assert_eq!(note("\n  a b \nc").first_line(), "a b");
    let fits = "変".repeat(120);
    assert_eq!(note(&fits).first_line(), fits);
    assert_eq!(note(&format!("{fits}x")).first_line(), format!("{fits}…"));
}
