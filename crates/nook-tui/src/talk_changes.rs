//! What the agent of a conversation has changed so far.
//!
//! This asks the daemon again and again while the conversation is on the screen, and keeps the
//! place where the user reads.

use std::borrow::Cow;
use std::time::{Duration, SystemTime};

use nook_protocol::changes::{Change, ChangesSoFar, Content, FileSoFar, MAX_FILE};
use nook_words::say;

use crate::doc::{Doc, Kind, LineKind, Pager};
use crate::patch::counts_of;

/// After an answer, before the daemon is asked again.
const PAUSE: Duration = Duration::from_millis(500);

/// The number of the computation, and the changes unless they are known.
pub(crate) type Answered = Result<(u64, Option<ChangesSoFar>), String>;

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct TalkChanges {
    known: Option<u64>,
    text: Option<Text>,
    failure: Option<String>,
    is_asked: bool,
    answered_at: Option<SystemTime>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
struct Text {
    total: u64,
    pager: Pager,
    /// The path, and the line of the text with which the file begins.
    files: Vec<(String, usize)>,
}

impl TalkChanges {
    /// If this returns true, an answer is expected.
    pub(crate) fn begin_to_ask(&mut self, now: SystemTime) -> bool {
        let is_early = self.answered_at.is_some_and(|at| {
            // A clock that was set back does not make it longer.
            now.duration_since(at).is_ok_and(|ago| ago < PAUSE)
        });
        let is_time = !self.is_asked && !is_early;
        self.is_asked |= is_time;
        is_time
    }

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

/// As far below the beginning of its file as before. `end` is the number of lines now.
fn moved(line: usize, before: &[(String, usize)], after: &[(String, usize)], end: usize) -> usize {
    let file = before.iter().rev().find(|(_, start)| *start <= line);
    let now = file.and_then(|(path, start)| {
        let at = after.iter().position(|(other, _)| other == path)?;
        let next = after.get(at + 1).map_or(end, |(_, next)| *next);
        Some((after[at].1 + line - start).min(next.saturating_sub(1)))
    });
    now.unwrap_or(line)
}

/// With the line where each file begins.
fn text_of(changes: &ChangesSoFar) -> (Doc, Vec<(String, usize)>) {
    let mut doc = Doc::new(Kind::Styled);
    let mut starts = Vec::new();
    if changes.total == 0 {
        doc.add(LineKind::Quiet, say!("Nothing has changed yet."));
    }
    let more = changes.total.saturating_sub(changes.files.len() as u64);
    if more > 0 {
        let line = say!(
            one "{count} more changed file not shown: there are too many changes.",
            many "{count} more changed files not shown: there are too many changes.",
            count = more
        );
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
    doc.add(
        LineKind::Quiet,
        say!("Files that Git ignores are not shown."),
    );
    (doc, starts)
}

fn about(file: &FileSoFar) -> Cow<'static, str> {
    const MB: u64 = 1024 * 1024;
    match &file.content {
        Content::Lines { added, deleted, .. } => counts_of(Some(*added), Some(*deleted)).into(),
        Content::Binary => say!(
            "not shown: binary, or larger than {size} MB",
            size = MAX_FILE / MB
        )
        .into(),
        Content::TooLarge { bytes } => say!(
            "not shown: too large with {size} MB",
            size = bytes.div_ceil(MB)
        )
        .into(),
        Content::Repository => say!("not shown: a Git repository of its own").into(),
        Content::Unreadable => say!("not shown: it cannot be read").into(),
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
mod tests;
