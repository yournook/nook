//! What the agent of a conversation has changed so far, as a text beside its screen.
//!
//! The daemon decides when it looks at the worktree. This asks it again and again
//! while the conversation is on the screen, and keeps the place where the user reads.

use std::borrow::Cow;
use std::time::{Duration, SystemTime};

use nook_protocol::changes::{Change, ChangesSoFar, Content, FileSoFar, MAX_FILE};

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
#[cfg_attr(test, derive(Clone))]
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
#[cfg_attr(test, derive(Clone))]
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
mod tests;
