//! What the history of a task shows for each event. They protect
//! `docs/task-history.md#what-the-entries-say`.

use super::What;

/// The words and the signs were agreed on in #478, and the terminal UI shows the same ones.
#[test]
fn each_entry_has_its_sign_and_word() {
    let cases = [
        (What::Stopped, "✗ stopped"),
        (What::Paused, "‖ stopped"),
        (What::Unreadable, "? unreadable"),
        (What::Retried, "↻ retried"),
        (What::WentOn, "↻ went on"),
        (What::Fixing, "↻ fixing"),
        (What::Solved, "✓ solved"),
        (What::NotSolved, "! not solved"),
        (What::Talked, "↻ talked"),
        (What::Rechecked, "↻ rechecked"),
        (What::Updated, "↻ updated"),
        (What::BeganAnew, "↻ began anew"),
        (What::AsBefore, "= as before"),
        (What::Waits, "‖ waits"),
        (What::GatesPassed, "✓ gates passed"),
        (What::ToReview, "! to review"),
        (What::Approved, "✓ approved"),
        (What::Rejected, "✗ rejected"),
        (What::NoStart, "✗ no start"),
        (What::NoResume, "‖ no resume"),
        (What::Merged, "✓ merged"),
        (What::Dropped, "✗ dropped"),
        (What::Cleaned, "✓ cleaned"),
    ];
    for (what, expected) in cases {
        assert_eq!(format!("{} {}", what.sign(), what.word()), expected);
    }
}
