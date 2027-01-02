//! What a person does about the evidence, which the daemon keeps: notes on lines, and what they have
//! looked at. It is sent from here, and until the daemon has a note, it is here.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::Context;
use nook_app_model::ask::Answer;
use nook_app_model::nook_protocol::reason::ReasonId;
use nook_app_model::notes::LinePlace;
use nook_app_model::review::{Attempt, Thing};
use nook_app_model::{Machine, TaskKey};
use nook_words::say;

use crate::nook::Nook;
use crate::told::Told;

/// A note that the daemon does not have yet, or could not take. A blank text removes the note of the
/// line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub task: TaskKey,
    pub attempt: Attempt,
    pub place: LinePlace,
    pub text: String,
}

impl Written {
    pub fn send(&self, machine: &Machine) -> Answer<()> {
        let (run, place) = (self.attempt.run, self.place.clone());
        let sent = machine.note_line(&self.task, run, place, &self.text);
        sent.map(|_| ())
    }

    fn is_on(&self, other: &Self) -> bool {
        (&self.task, &self.place) == (&other.task, &other.place)
    }
}

#[derive(Default)]
pub(crate) struct Unsaid {
    pub(crate) notes: Vec<Written>,
    /// The daemon was told that these were seen in the run.
    seen: HashSet<(TaskKey, u32, ReasonId)>,
}

/// Those on the lines of one attempt, in the order of the files.
pub type Notes = Vec<(LinePlace, String)>;

#[must_use]
pub fn on<'a>(notes: &'a Notes, place: &LinePlace) -> Option<&'a str> {
    let mut notes = notes.iter();
    let (_, text) = notes.find(|(of, _)| of == place)?;
    Some(text)
}

impl Nook {
    #[must_use]
    pub fn notes(&self, task: &TaskKey, attempt: &Attempt) -> Notes {
        let now = self.snapshot().task(task);
        // The lines of another attempt have other numbers.
        let now = now.filter(|now| (now.runs, &now.commit) == (attempt.run, &attempt.commit));
        let of_daemon = now.map_or_else(Vec::new, |now| now.open_notes());
        let of_daemon = of_daemon.into_iter().filter(|note| !note.is_gone);
        let written = self.unsaid.notes.iter();
        let written = written.filter(|it| (&it.task, &it.attempt) == (task, attempt));
        let written = written.map(|it| (it.place.clone(), it.text.clone()));
        let mut notes: Notes = written.collect();
        for note in of_daemon {
            if on(&notes, &note.place).is_none() {
                notes.push((note.place.clone(), note.text.clone()));
            }
        }
        notes.retain(|(_, text)| !text.is_empty());
        notes.sort();
        notes
    }

    pub fn write_note(&mut self, mut note: Written, cx: &mut Context<Self>) {
        note.text = note.text.trim().to_owned();
        let before = self.notes(&note.task, &note.attempt);
        if on(&before, &note.place).unwrap_or_default() == note.text {
            return;
        }
        self.unsaid.notes.retain(|it| !it.is_on(&note));
        self.unsaid.notes.push(note.clone());
        cx.notify();
        let sent = note.clone();
        self.tell_daemon(
            move |machine| sent.send(machine),
            move |nook, answer, cx| {
                // It can be another text by now, or have gone along with a rejection.
                if !nook.unsaid.notes.contains(&note) {
                    return;
                }
                match answer {
                    Ok(()) => nook.forget_note(&note),
                    Err(failure) => {
                        let what = say!("The note is only in this window.");
                        Told::failed(what, &failure).tell_in_front(cx);
                    }
                }
            },
            cx,
        );
    }

    /// The daemon has it.
    pub(crate) fn forget_note(&mut self, note: &Written) {
        self.unsaid.notes.retain(|it| it != note);
    }

    pub fn settle_note(
        &self,
        task: &TaskKey,
        number: u64,
        is_settled: bool,
        cx: &mut Context<Self>,
    ) {
        let task = task.clone();
        self.tell_daemon(
            move |machine| machine.settle_note(&task, number, is_settled),
            |_, answer, cx| {
                if let Err(failure) = answer {
                    let what = say!("The note stays as it is.");
                    Told::failed(what, &failure).tell_in_front(cx);
                }
            },
            cx,
        );
    }

    /// As soon as the evidence of the thing is on the screen. If it cannot be sent, the person looks
    /// once more.
    pub fn note_seen(&mut self, task: &TaskKey, run: u32, thing: &Thing, cx: &mut Context<Self>) {
        let now = self.snapshot().task(task);
        if now.is_none_or(|now| thing.was_seen(now)) {
            return;
        }
        let ids = thing.whys.iter().map(|why| why.id.clone());
        let told: Vec<_> = ids.map(|id| (task.clone(), run, id)).collect();
        if told.iter().all(|it| self.unsaid.seen.contains(it)) {
            return;
        }
        self.unsaid.seen.extend(told.iter().cloned());
        let (task, thing) = (task.clone(), thing.clone());
        self.tell_daemon(
            move |machine| machine.see(&task, run, &thing),
            move |nook, _, _| nook.unsaid.seen.retain(|it| !told.contains(it)),
            cx,
        );
    }

    /// In a thread of its own, as in [`ask`](crate::nook::ask), whatever window is open.
    fn tell_daemon<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Answer<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let machine = Arc::clone(self.machine());
        let (answer, answered) = async_channel::bounded(1);
        std::thread::spawn(move || {
            // The app can be closing.
            let _ = answer.send_blocking(work(&machine));
        });
        cx.spawn(async move |nook, cx| {
            let Ok(answer) = answered.recv().await else {
                return;
            };
            let _ = nook.update(cx, |nook, cx| {
                then(nook, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
