//! What a person wrote on the lines of the changes, and at which reasons they have looked. Both are
//! kept here, so that they see the same in every window and on every device, see
//! `docs/task-model.md#notes-on-lines`.

use nook_protocol::event::{Event, LineNoteSettled, LineNoted, ReasonsSeen};
use nook_protocol::line_note::{LinePlace, MOST_BYTES, Side};
use nook_protocol::reason::ReasonId;

use super::Scheduler;
use super::task_text::{ends, no_commit};
use crate::Error;
use crate::records::task::{Seen, Task, TaskId};
use crate::repository::lines;
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    pub(crate) async fn note_line(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        place: LinePlace,
        text: String,
    ) -> Result<Task, Error> {
        let (seen, text) = (seen.into(), text.trim().to_owned());
        let id = seen.task;
        self.blocking(move |this| {
            let repo = Registry::load(&this.0.nook)?
                .find_by_name(&project)?
                .git_dir;
            let mut store = this.open_store(&project)?;
            seen.ensure_still(&store.task(id)?)?;
            let [base, commit] = ends(&store, id)?.ok_or_else(|| no_commit(id))?;
            let commit = match place.side {
                Side::Old => base,
                Side::New => commit,
            };
            let code = lines::read(&repo, &commit, &place.path, place.line)?;
            let code = code.ok_or_else(|| {
                let LinePlace { path, line, .. } = &place;
                Error::other(format!("{path} has no line {line} in the changes"))
            })?;
            let noted = LineNoted {
                place,
                code,
                commit,
                text,
            };
            store.record_checked(id, |task| {
                // Another run since would have other lines.
                seen.ensure_still(task)?;
                ensure_open(task)?;
                let there = task.note_on(&noted.place).map(|note| note.number);
                ensure_room(task, there, (&noted.place, &noted.code, &noted.text))?;
                Ok((there.is_some() || !noted.text.is_empty()).then_some(Event::LineNoted(noted)))
            })
        })
        .await
    }

    pub(crate) async fn settle_note(
        &self,
        project: ProjectName,
        id: TaskId,
        number: u64,
        settled: bool,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.open_store(&project)?.record_checked(id, |task| {
                ensure_open(task)?;
                let mut notes = task.line_notes.iter();
                let note = { notes.find(|note| note.number == number) }
                    .ok_or_else(|| Error::other(format!("task {id} has no such note anymore")))?;
                if !settled {
                    ensure_room(task, Some(number), (&note.place, &note.code, &note.text))?;
                }
                let change = LineNoteSettled { number, settled };
                Ok((note.is_settled != settled).then_some(Event::LineNoteSettled(change)))
            })
        })
        .await
    }

    pub(crate) async fn see_reasons(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        reasons: Vec<ReasonId>,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        self.blocking(move |this| {
            this.open_store(&project)?
                .record_checked(seen.task, |task| {
                    seen.ensure_still(task)?;
                    let reasons = task.not_seen(reasons);
                    let new = ReasonsSeen { reasons };
                    Ok((!new.reasons.is_empty()).then_some(Event::ReasonsSeen(new)))
                })
        })
        .await
    }
}

fn ensure_open(task: &Task) -> Result<(), Error> {
    if task.state.is_closed() {
        return Err(Error::other(format!("task {} is {}", task.id, task.state)));
    }
    Ok(())
}

/// What the agent is told has to fit in what the system lets a program be started with. The new
/// note can take the place of the one with the number `replaced`.
fn ensure_room(
    task: &Task,
    replaced: Option<u64>,
    (place, code, text): (&LinePlace, &str, &str),
) -> Result<(), Error> {
    let length =
        |place: &LinePlace, code: &str, text: &str| place.path.len() + code.len() + text.len();
    let others = { task.open_notes().into_iter() }.filter(|note| Some(note.number) != replaced);
    let others = others.map(|note| length(&note.place, &note.code, &note.text));
    if others.sum::<usize>() + length(place, code, text) > MOST_BYTES {
        let most = MOST_BYTES / 1024;
        return Err(Error::other(format!(
            "the notes on task {} would be too long for its agent, {most} KiB at most; settle one, \
             or write less",
            task.id
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
