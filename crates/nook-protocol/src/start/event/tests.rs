use super::StartConflict;
use super::samples::sample_conflict;
use crate::task::TaskId;

#[test]
fn the_ways_out_name_what_can_be_corrected_and_what_can_be_taken_away() {
    // The change of the merged task 5 is in the base branch, so only task 6 can change.
    assert_eq!(
        sample_conflict().ways_out(TaskId::new(7).unwrap()),
        "correct task 6, or run `nook task change 7` with --not-after 5 or --not-after 6, \
         or give it up with `nook task drop 7`"
    );
}

#[test]
fn the_name_of_a_file_cannot_change_what_the_terminal_shows() {
    let conflict = StartConflict {
        files: vec!["a\u{1b}[2J\nb".to_owned(), "c".to_owned()],
        ..sample_conflict()
    };
    assert_eq!(
        conflict.to_string(),
        r"the changes of task 5 (merged) and task 6 conflict in a\u{1b}[2J b, c"
    );
}
