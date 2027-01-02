use std::path::Path;

use nook_protocol::event::{DiffSummary, FileChange, FollowedLine, LineNow};
use nook_protocol::line_note::{LineNote, LinePlace, Side};
use nook_test_support::{TempHome, TestRepo};

use super::follow_all;

const PATH: &str = "src/a.rs";

fn note(number: u64, (side, line): (Side, u32), code: &str, commit: &str) -> LineNote {
    LineNote {
        number,
        place: LinePlace {
            path: PATH.to_owned(),
            line,
            side,
        },
        code: code.to_owned(),
        commit: commit.to_owned(),
        run: 1,
        text: "Why?".to_owned(),
        is_settled: false,
        is_gone: false,
    }
}

fn changes(base: &str, paths: &[&str]) -> DiffSummary {
    let files = paths.iter().map(|&path| FileChange {
        path: path.to_owned(),
        is_new: false,
        added: Some(1),
        deleted: Some(1),
    });
    DiffSummary {
        base_commit: base.to_owned(),
        files: files.collect(),
        skips_ci: Some(false),
    }
}

fn now(repo: &Path, note: &LineNote, changes: &DiffSummary, commit: &str) -> Option<LineNow> {
    let mut lines = follow_all(repo, std::slice::from_ref(note), changes, commit);
    let FollowedLine { number, now } = lines.pop().unwrap();
    assert_eq!((number, lines.len()), (note.number, 0));
    now
}

fn at(line: u32, commit: &str) -> Option<LineNow> {
    let commit = commit.to_owned();
    Some(LineNow { line, commit })
}

/// Protects `docs/task-model.md#notes-on-lines`.
#[test]
fn a_note_goes_with_its_line_into_the_new_changes() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    let commit = |lines: &str| {
        repo.write(PATH, lines);
        repo.commit("lines")
    };
    let base = commit("a\nb\nc\nd\n");
    let first = commit("a\nc\nd\nnew\n");
    let second = commit("x\na\nc\nd\nnew\n");
    // The base branch got two lines on top, and the task brings back what it removed.
    let newer_base = commit("1\n2\na\nb\nc\nd\n");
    let merged = commit("1\n2\na\nc\nd\nnew\n");
    let back = commit("1\n2\na\nb\nc\nd\nnew\n");

    let new = note(7, (Side::New, 4), "new", &first);
    let old = note(8, (Side::Old, 2), "b", &base);
    for (note, base, commit, expected) in [
        (&new, &base, &second, at(5, &second)),
        (&old, &base, &second, at(2, &base)),
        (&new, &newer_base, &merged, at(6, &merged)),
        (&old, &newer_base, &merged, at(4, &newer_base)),
        (&old, &newer_base, &back, None),
    ] {
        let found = now(repo.path(), note, &changes(base, &[PATH]), commit);
        assert_eq!(found, expected, "{note:?}");
    }

    let others = changes(&base, &["src/b.rs"]);
    assert_eq!(now(repo.path(), &new, &others, &second), None);
    let unknown = note(
        9,
        (Side::New, 1),
        "a",
        "0123456789012345678901234567890123456789",
    );
    let all = changes(&base, &[PATH]);
    assert_eq!(now(repo.path(), &unknown, &all, &second), None);
}
