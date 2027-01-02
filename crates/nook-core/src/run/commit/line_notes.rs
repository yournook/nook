//! After a run, a note of a person goes with its line, see `docs/task-model.md#notes-on-lines`.

use std::collections::HashMap;
use std::path::Path;

use nook_protocol::event::{DiffSummary, FollowedLine, LineNotesFollowed, LineNow};
use nook_protocol::line_note::{LineNote, Side};
use tokio::task::spawn_blocking;

use crate::Error;
use crate::records::task::Task;
use crate::repository::lines::Moves;
use crate::repository::task_git::TaskGit;
use crate::system::error::describe;

/// Where the open notes are in the changes that `summary` is about. A settled note stays where it
/// was. `None` if there are no open notes.
pub(super) async fn follow(
    task: &Task,
    git: &TaskGit,
    (summary, commit): (&DiffSummary, &str),
) -> Option<LineNotesFollowed> {
    let notes: Vec<_> = task.open_notes().into_iter().cloned().collect();
    if notes.is_empty() {
        return None;
    }
    let repo = git.common_dir().to_path_buf();
    let (summary, commit) = (summary.clone(), commit.to_owned());
    let followed = spawn_blocking(move || follow_all(&repo, &notes, &summary, &commit));
    let lines = followed.await.expect("following a line does not panic");
    Some(LineNotesFollowed { lines })
}

/// The task goes on also if Git fails. The note then stays with the line that it was written on.
fn follow_all(
    repo: &Path,
    notes: &[LineNote],
    summary: &DiffSummary,
    commit: &str,
) -> Vec<FollowedLine> {
    let mut changes = Changes {
        repo,
        known: HashMap::new(),
    };
    let lines = notes.iter().map(|note| {
        let now = changes.find(note, summary, commit).unwrap_or_else(|error| {
            let error = describe(&error);
            tracing::warn!(note.number, error, "could not find the line of a note");
            None
        });
        FollowedLine {
            number: note.number,
            now,
        }
    });
    lines.collect()
}

struct Changes<'a> {
    repo: &'a Path,
    known: HashMap<[String; 3], Moves>,
}

impl Changes<'_> {
    fn find(
        &mut self,
        note: &LineNote,
        summary: &DiffSummary,
        commit: &str,
    ) -> Result<Option<LineNow>, Error> {
        let (path, base) = (&note.place.path, &summary.base_commit);
        if !summary.files.iter().any(|file| file.path == *path) {
            return Ok(None);
        }
        let has_it = match note.place.side {
            Side::Old => base,
            Side::New => commit,
        };
        let moves = self.between(&note.commit, has_it, path)?;
        let Some(line) = moves.follow(note.place.line, &note.code) else {
            return Ok(None);
        };
        // The task can have brought back what it removed.
        let is_back = note.place.side == Side::Old && { self.between(base, commit, path)? }
            .same(line)
            .is_some();
        Ok((!is_back).then(|| LineNow {
            line,
            commit: has_it.to_owned(),
        }))
    }

    fn between(&mut self, before: &str, after: &str, path: &str) -> Result<&Moves, Error> {
        let key = [before, after, path].map(str::to_owned);
        if !self.known.contains_key(&key) {
            let moves = Moves::between(self.repo, before, after, path)?;
            self.known.insert(key.clone(), moves);
        }
        Ok(&self.known[&key])
    }
}

#[cfg(test)]
mod tests;
