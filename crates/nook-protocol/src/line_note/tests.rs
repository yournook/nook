use super::event::{FollowedLine, LineNoteSettled, LineNoted, LineNotesFollowed, LineNow};
use super::{LinePlace, Side};
use crate::event::{Event, RecordedEvent};
use crate::task::samples::task;
use crate::task::{Task, TaskState};
use std::time::UNIX_EPOCH;

fn at(path: &str, line: u32, side: Side) -> LinePlace {
    LinePlace {
        path: path.to_owned(),
        line,
        side,
    }
}

fn apply(task: Task, seq: u64, event: Event) -> Task {
    let recorded = RecordedEvent {
        seq,
        task: task.id,
        recorded_at: UNIX_EPOCH,
        event,
    };
    Task::after(Some(task), &recorded).unwrap()
}

fn write(task: Task, seq: u64, place: LinePlace, text: &str) -> Task {
    let noted = LineNoted {
        place,
        code: "  }".to_owned(),
        commit: "c1".to_owned(),
        text: text.to_owned(),
    };
    apply(task, seq, Event::LineNoted(noted))
}

fn settle(task: Task, number: u64, settled: bool) -> Task {
    let change = LineNoteSettled { number, settled };
    apply(task, 90, Event::LineNoteSettled(change))
}

fn follow(task: Task, lines: &[(u64, Option<u32>)]) -> Task {
    let lines = lines.iter().map(|&(number, line)| FollowedLine {
        number,
        now: line.map(|line| LineNow {
            line,
            commit: "c2".to_owned(),
        }),
    });
    let followed = LineNotesFollowed {
        lines: lines.collect(),
    };
    apply(task, 91, Event::LineNotesFollowed(followed))
}

/// Protects `docs/task-model.md#notes-on-lines`.
#[test]
fn a_rejection_has_a_line_for_each_open_note_and_then_the_reason() {
    let mut task = task(TaskState::NeedsReview);
    assert_eq!(task.why_rejected(" \n"), "");
    assert_eq!(task.why_rejected(" No. "), "No.");
    task = write(task, 10, at("src/b.rs", 3, Side::New), "Why?");
    task = write(
        task,
        11,
        at("src/a.rs", 20, Side::New),
        "Name it.\nAnd test it.",
    );
    task = write(task, 12, at("src/a.rs", 9, Side::New), "Settled.");
    task = write(task, 13, at("src/a.rs", 9, Side::Old), "Keep this.");
    task = settle(task, 12, true);
    let notes = "src/a.rs:9 (removed)  Keep this.\n\
                 src/a.rs:20  Name it.\n  And test it.\n\
                 src/b.rs:3  Why?";
    assert_eq!(task.why_rejected(""), notes);
    let both = format!("{notes}\n\nThe rest is good.");
    assert_eq!(task.why_rejected("The rest is good."), both);

    task = follow(task, &[(10, None), (11, Some(25)), (13, Some(9))]);
    let notes = "src/a.rs:9 (removed)  Keep this.\n\
                 src/a.rs:25  Name it.\n  And test it.\n\
                 src/b.rs:3  Why?\n  (on an earlier version of the line: })";
    assert_eq!(task.why_rejected(""), notes);
}

#[test]
fn a_note_takes_the_place_of_the_one_on_its_line() {
    let place = at("src/a.rs", 20, Side::New);
    let mut task = task(TaskState::NeedsReview);
    task = write(task, 10, place.clone(), "First.");
    task.runs = 2;
    assert_eq!(task.new_notes(), 0, "it is of the first run");
    task = write(task, 11, place.clone(), "Second.");
    let note = task.note_on(&place).unwrap();
    assert_eq!((note.number, note.text.as_str()), (10, "Second."));
    assert_eq!((task.line_notes.len(), task.new_notes()), (1, 1));

    // A settled one keeps what it says, and so does one whose line is gone.
    task = settle(task, 10, true);
    assert_eq!((task.note_on(&place), task.new_notes()), (None, 0));
    task = write(task, 12, place.clone(), "Third.");
    task = follow(task, &[(12, None)]);
    assert_eq!(task.note_on(&place), None);
    task = write(task, 13, place.clone(), "Fourth.");
    task = write(task, 14, place.clone(), "");
    let left: Vec<_> = { task.line_notes.iter() }
        .map(|note| (note.number, note.is_settled, note.is_gone))
        .collect();
    assert_eq!(left, [(10, true, false), (12, false, true)]);

    task = settle(task, 10, false);
    assert_eq!(task.open_notes().len(), 2);
}

#[test]
fn a_note_goes_with_its_line_and_stays_where_the_line_was_if_it_is_gone() {
    let mut task = task(TaskState::NeedsReview);
    task = write(task, 10, at("src/a.rs", 20, Side::New), "Name it.");
    task = write(task, 11, at("src/a.rs", 30, Side::New), "Test it.");
    task = follow(task, &[(10, Some(24)), (11, None)]);
    let places = |task: &Task| -> Vec<_> {
        let notes = task.line_notes.iter();
        notes
            .map(|note| (note.place.line, note.commit.clone(), note.is_gone))
            .collect()
    };
    let gone = (30, "c1".to_owned(), true);
    assert_eq!(places(&task), [(24, "c2".to_owned(), false), gone]);
    // The next run can bring it back.
    task = follow(task, &[(11, Some(31))]);
    let back = (31, "c2".to_owned(), false);
    assert_eq!(places(&task), [(24, "c2".to_owned(), false), back]);
}
