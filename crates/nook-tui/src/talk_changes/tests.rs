use std::time::{Duration, UNIX_EPOCH};

use nook_protocol::changes::{Change, ChangesSoFar, Content, FileSoFar};

use super::{PAUSE, TalkChanges};
use crate::doc::LineKind;
use crate::fixtures::{numbered, so_far};

fn changes(files: Vec<FileSoFar>) -> ChangesSoFar {
    let total = files.len() as u64;
    ChangesSoFar { files, total }
}

/// The changes after `files` were answered.
fn answered(shown: &mut TalkChanges, files: ChangesSoFar) {
    shown.answered(Ok((1, Some(files))), UNIX_EPOCH);
}

/// The lines in view on `rows` rows, with their kinds.
fn view(shown: &mut TalkChanges, rows: usize) -> Vec<(LineKind, String)> {
    let pager = shown.pager().unwrap();
    let rows = pager.view(70, rows, None);
    let lines = rows.into_iter();
    lines
        .map(|row| (pager.doc.line_kind(row.line), row.text))
        .collect()
}

#[test]
fn each_file_has_its_counts_and_its_lines_or_why_they_are_not_there() {
    let without = |path: &str, change, content| FileSoFar {
        path: path.to_owned(),
        change,
        content,
    };
    let patch = "old mode 100644\nnew mode 100755\n@@ -1,2 +1,2 @@ fn\n same\n-old\n+new\n\\ No newline at end of file\n";
    let mut found = changes(vec![
        so_far("a.rs", Change::Modified, (1, 1), patch),
        without("b.png", Change::Deleted, Content::Binary),
        without(
            "c.iso",
            Change::Added,
            Content::TooLarge { bytes: 100 << 20 },
        ),
        without("d/", Change::Added, Content::Repository),
        without("e", Change::Added, Content::Unreadable),
    ]);
    found.total = 6;
    let mut shown = TalkChanges::default();

    answered(&mut shown, found);

    let expected = [
        (
            LineKind::Quiet,
            "1 more changed file not shown: there are too many changes.",
        ),
        (LineKind::Plain, ""),
        (LineKind::File, "M a.rs  +1 -1"),
        (LineKind::Quiet, "old mode 100644"),
        (LineKind::Quiet, "new mode 100755"),
        (LineKind::Hunk, "@@ -1,2 +1,2 @@ fn"),
        (LineKind::Plain, " same"),
        (LineKind::Removed, "-old"),
        (LineKind::Added, "+new"),
        (LineKind::Quiet, "\\ No newline at end of file"),
        (LineKind::Plain, ""),
        (
            LineKind::File,
            "D b.png  not shown: binary, or larger than 1 MB",
        ),
        (LineKind::Plain, ""),
        (LineKind::File, "A c.iso  not shown: too large with 100 MB"),
        (LineKind::Plain, ""),
        (
            LineKind::File,
            "A d/  not shown: a Git repository of its own",
        ),
        (LineKind::Plain, ""),
        (LineKind::File, "A e  not shown: it cannot be read"),
        (LineKind::Plain, ""),
        (LineKind::Quiet, "Files that Git ignores are not shown."),
    ];
    assert_eq!(
        view(&mut shown, 40),
        expected.map(|(kind, line)| (kind, line.to_owned()))
    );
}

#[test]
fn the_place_where_the_user_reads_stays_when_a_file_above_changes() {
    let file = |path, lines: u64| {
        let patch = numbered(&format!("+{path}"), lines);
        so_far(path, Change::Added, (lines, 0), &patch)
    };
    let first = |shown: &mut TalkChanges| view(shown, 3).swap_remove(0).1;
    let mut shown = TalkChanges::default();
    answered(&mut shown, changes(vec![file("b", 20), file("c", 20)]));
    view(&mut shown, 3);
    // The heading of `b`, its 20 lines, an empty one, the heading of `c`, and 4 lines.
    shown.pager().unwrap().scroll(26);
    assert_eq!(first(&mut shown), "+c 4");

    answered(
        &mut shown,
        changes(vec![file("a", 9), file("b", 30), file("c", 20)]),
    );
    assert_eq!(first(&mut shown), "+c 4");
    // What is gone was the end of the file.
    answered(
        &mut shown,
        changes(vec![file("b", 1), file("c", 2), file("d", 9)]),
    );
    assert_eq!(first(&mut shown), "");
    answered(&mut shown, changes(vec![file("a", 30)]));
    view(&mut shown, 3);
}

#[test]
fn a_clock_that_was_set_back_does_not_stop_the_questions() {
    let mut shown = TalkChanges::default();
    let at = UNIX_EPOCH + Duration::from_hours(9);
    assert!(shown.begin_to_ask(at));
    assert!(!shown.begin_to_ask(at + PAUSE));
    shown.answered(Ok((1, None)), at);
    assert!(!shown.begin_to_ask(at + PAUSE / 2));
    assert!(shown.begin_to_ask(UNIX_EPOCH));
}
