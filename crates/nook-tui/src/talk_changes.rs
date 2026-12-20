//! What the agent of a conversation has changed so far, as a text beside its screen.
//!
//! The daemon decides when it looks at the worktree. This asks it again and again
//! while the conversation is on the screen, and keeps the place where the user reads.

use std::borrow::Cow;
use std::time::{Duration, SystemTime};

use nook_core::changes::{Change, ChangesSoFar, Content, FileSoFar, MAX_FILE};

use crate::doc::{Doc, Kind, LineKind, Pager};
use crate::patch::counts_of;

/// How long to wait after an answer before the daemon is asked again.
const PAUSE: Duration = Duration::from_millis(500);

/// What is never in the text.
const IGNORED: &str = "Files that Git ignores are not shown.";

/// The answer of the daemon: the number of the computation, and the changes unless they
/// are known.
pub(crate) type Answered = Result<(u64, Option<ChangesSoFar>), String>;

/// The changes of one conversation.
#[derive(Debug, Default)]
pub(crate) struct TalkChanges {
    /// The computation that the text is from.
    known: Option<u64>,
    text: Option<Text>,
    /// Why the daemon could not answer the last time.
    failure: Option<String>,
    is_asked: bool,
    answered_at: Option<SystemTime>,
}

#[derive(Debug)]
struct Text {
    total: u64,
    pager: Pager,
    /// The path of each file, and the line of the text with which it begins.
    files: Vec<(String, usize)>,
}

impl TalkChanges {
    /// Whether it is time to ask the daemon. An answer is expected then.
    pub(crate) fn begin_to_ask(&mut self, now: SystemTime) -> bool {
        let is_early = self.answered_at.is_some_and(|at| {
            // A clock that was set back does not make it longer.
            now.duration_since(at).is_ok_and(|ago| ago < PAUSE)
        });
        let is_time = !self.is_asked && !is_early;
        self.is_asked |= is_time;
        is_time
    }

    /// The computation that this knows, which the daemon is told.
    pub(crate) fn known(&self) -> Option<u64> {
        self.known
    }

    pub(crate) fn answered(&mut self, answer: Answered, now: SystemTime) {
        (self.is_asked, self.answered_at) = (false, Some(now));
        self.failure = None;
        match answer {
            Err(failure) => self.failure = Some(failure),
            Ok((computation, changes)) => {
                self.known = Some(computation);
                if let Some(changes) = changes {
                    self.show(&changes);
                }
            }
        }
    }

    fn show(&mut self, changes: &ChangesSoFar) {
        let (doc, files) = text_of(changes);
        match &mut self.text {
            None => {
                self.text = Some(Text {
                    total: changes.total,
                    pager: Pager::new(doc, false),
                    files,
                });
            }
            Some(text) => {
                let before = std::mem::replace(&mut text.files, files);
                let after = &text.files;
                text.total = changes.total;
                let end = doc.len();
                let moved = |line| moved(line, &before, after, end);
                text.pager.replace_and_move(doc, moved);
            }
        }
    }

    /// The number of changed files, once it is known.
    pub(crate) fn total(&self) -> Option<u64> {
        self.text.as_ref().map(|text| text.total)
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    pub(crate) fn pager(&mut self) -> Option<&mut Pager> {
        self.text.as_mut().map(|text| &mut text.pager)
    }
}

/// Where the text of a file that was at `line` is now: as far below the beginning of
/// its file as before. `end` is the number of lines now.
fn moved(line: usize, before: &[(String, usize)], after: &[(String, usize)], end: usize) -> usize {
    let file = before.iter().rev().find(|(_, start)| *start <= line);
    let now = file.and_then(|(path, start)| {
        let at = after.iter().position(|(other, _)| other == path)?;
        let next = after.get(at + 1).map_or(end, |(_, next)| *next);
        Some((after[at].1 + line - start).min(next.saturating_sub(1)))
    });
    now.unwrap_or(line)
}

/// The text for `changes`, and where each file begins in it.
fn text_of(changes: &ChangesSoFar) -> (Doc, Vec<(String, usize)>) {
    let mut doc = Doc::new(Kind::Styled);
    let mut starts = Vec::new();
    if changes.total == 0 {
        doc.add(LineKind::Quiet, "Nothing has changed yet.");
    }
    let more = changes.total.saturating_sub(changes.files.len() as u64);
    if more > 0 {
        let files = if more == 1 { "file" } else { "files" };
        let line = format!("{more} more changed {files} not shown: there are too many changes.");
        doc.add(LineKind::Quiet, &line);
        doc.add(LineKind::Plain, "");
    }
    for file in &changes.files {
        starts.push((file.path.clone(), doc.len()));
        let mark = match file.change {
            Change::Added => 'A',
            Change::Modified => 'M',
            Change::Deleted => 'D',
        };
        let heading = format!("{mark} {}  {}", file.path, about(file));
        doc.add(LineKind::File, &heading);
        if let Content::Lines { patch, .. } = &file.content {
            for line in patch.split_inclusive(|&byte| byte == b'\n') {
                let line = String::from_utf8_lossy(line.strip_suffix(b"\n").unwrap_or(line));
                doc.add(kind_of(&line), &line);
            }
        }
        doc.add(LineKind::Plain, "");
    }
    doc.add(LineKind::Quiet, IGNORED);
    (doc, starts)
}

/// What follows the name of a file: its line counts, or why its lines are not there.
fn about(file: &FileSoFar) -> Cow<'static, str> {
    const MB: u64 = 1024 * 1024;
    match &file.content {
        Content::Lines { added, deleted, .. } => counts_of(Some(*added), Some(*deleted)).into(),
        Content::Binary => format!("not shown: binary, or larger than {} MB", MAX_FILE / MB).into(),
        Content::TooLarge { bytes } => {
            format!("not shown: too large with {} MB", bytes.div_ceil(MB)).into()
        }
        Content::Repository => "not shown: a Git repository of its own".into(),
        Content::Unreadable => "not shown: it cannot be read".into(),
    }
}

fn kind_of(line: &str) -> LineKind {
    match line.as_bytes().first() {
        Some(b'+') => LineKind::Added,
        Some(b'-') => LineKind::Removed,
        Some(b'@') => LineKind::Hunk,
        Some(b' ') | None => LineKind::Plain,
        // A change of the mode, or that the last line has no line break.
        _ => LineKind::Quiet,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use nook_core::changes::{Change, ChangesSoFar, Content, FileSoFar};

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
}
