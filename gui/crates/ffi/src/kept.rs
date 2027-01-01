//! What only this device knows of a computer: which reasons were seen, and the notes that were not
//! sent yet.

use std::fs;
use std::io::{self, Write as _};
use std::path::PathBuf;

use nook_app_model::TaskKey;
use nook_app_model::notes::{Notes, Side};
use nook_app_model::review::Seen;
use serde::{Deserialize, Serialize};

/// Of notes, and of texts. The oldest ones are forgotten.
const MOST_DRAFTS: usize = 100;

pub(crate) struct Kept {
    dir: PathBuf,
    pub(crate) seen: Seen,
    drafts: Vec<Draft>,
    texts: Vec<Written>,
}

/// What a text is for that a person writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum About {
    NewTask,
    Action {
        task: TaskKey,
        by: String,
    },
    Note {
        task: TaskKey,
        run: u32,
        path: String,
        side: Side,
        line: u32,
    },
}

/// It is kept with each letter, because a sheet can close at any time: by a tap, with another
/// size of the window, or with the app.
#[derive(Serialize, Deserialize)]
struct Written {
    about: About,
    /// The run of the task that the text is about, if it can also be sent in a later one.
    #[serde(default)]
    run: Option<u32>,
    /// What was there before the person wrote.
    began: String,
    text: String,
}

#[derive(Serialize, Deserialize)]
struct Draft {
    task: TaskKey,
    /// The lines of another run are others.
    run: u32,
    notes: Notes,
}

impl Kept {
    pub(crate) fn read(dir: PathBuf) -> Self {
        let seen = Seen::read(&dir.join("seen.json"));
        let drafts = fs::read(dir.join("notes.json")).unwrap_or_default();
        let texts = fs::read(dir.join("texts.json")).unwrap_or_default();
        Self {
            dir,
            seen,
            drafts: serde_json::from_slice(&drafts).unwrap_or_default(),
            texts: serde_json::from_slice(&texts).unwrap_or_default(),
        }
    }

    pub(crate) fn notes(&self, task: &TaskKey, run: u32) -> Notes {
        let mut drafts = self.drafts.iter();
        let draft = drafts.find(|it| it.task == *task && it.run == run);
        draft.map_or_default(|it| it.notes.clone())
    }

    pub(crate) fn set_notes(&mut self, task: &TaskKey, run: u32, notes: Notes) -> io::Result<()> {
        self.drafts.retain(|it| it.task != *task);
        if !notes.is_empty() {
            let task = task.clone();
            self.drafts.push(Draft { task, run, notes });
        }
        let too_many = self.drafts.len().saturating_sub(MOST_DRAFTS);
        self.drafts.drain(..too_many);
        self.write("notes", &self.drafts)
    }

    /// The rejection had these notes in it. Those of a later run, and any written since, stay.
    pub(crate) fn sent(&mut self, task: &TaskKey, run: u32, notes: &Notes) {
        if self.notes(task, run) == *notes {
            // To keep them longer does no harm.
            let _ = self.set_notes(task, run, Notes::default());
        }
    }

    /// What is in the field, which would begin with `begins` if nothing had been written.
    pub(crate) fn text(&self, about: &About, begins: &str) -> String {
        let Some(kept) = self.texts.iter().find(|it| it.about == *about) else {
            return begins.to_owned();
        };
        if kept.began == begins {
            return kept.text.clone();
        }
        // The notes before the reason are others now.
        match kept.text.strip_prefix(&kept.began) {
            Some(written) => format!("{begins}{written}"),
            None => kept.text.clone(),
        }
    }

    /// Whether what [`Kept::text`] gives was written about a run before this one.
    pub(crate) fn is_of_earlier_run(&self, about: &About, run: u32) -> bool {
        let mut texts = self.texts.iter();
        let kept = texts.find(|it| it.about == *about);
        kept.and_then(|it| it.run).is_some_and(|was| was < run)
    }

    /// Nothing is kept if the person has written nothing. That it cannot be written is not said
    /// with each letter: the text is still on the screen.
    pub(crate) fn set_text(&mut self, about: About, run: Option<u32>, begins: &str, text: &str) {
        let before = self.texts.iter().position(|it| it.about == about);
        let before = before.map(|at| self.texts.remove(at));
        if text != begins {
            self.texts.push(Written {
                about,
                // What goes on with an older text is still about the older run.
                run: before.map_or(run, |it| it.run),
                began: begins.to_owned(),
                text: text.to_owned(),
            });
        }
        let too_many = self.texts.len().saturating_sub(MOST_DRAFTS);
        self.texts.drain(..too_many);
        let _ = self.write("texts", &self.texts);
    }

    /// What the person has written since then stays.
    pub(crate) fn sent_text(&mut self, about: &About, sent: &str) {
        self.texts
            .retain(|it| it.about != *about || it.text != sent);
        let _ = self.write("texts", &self.texts);
    }

    fn write(&self, name: &str, what: &impl Serialize) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let new = self.dir.join(format!("{name}.new"));
        fs::File::create(&new)?.write_all(&serde_json::to_vec(what)?)?;
        fs::rename(new, self.dir.join(format!("{name}.json")))
    }

    /// It does no harm if it cannot be written: the person looks once more.
    pub(crate) fn write_seen(&self) {
        let _ = self.seen.write(&self.dir.join("seen.json"));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn key(task: u64) -> TaskKey {
        serde_json::from_value(serde_json::json!({
            "machine": "studio", "project": "app", "task": task,
        }))
        .unwrap()
    }

    fn note(text: &str) -> Notes {
        let mut notes = Notes::default();
        notes.write("src/login.ts", (Side::New, 12), text);
        notes
    }

    #[test]
    fn notes_are_there_again_after_a_restart_but_only_for_the_run_that_they_are_about() {
        let dir = tempfile::tempdir().unwrap();
        // The directory is made with the first note.
        let dir = dir.path().join("studio");
        let mut kept = Kept::read(dir.clone());
        kept.set_notes(&key(1), 2, note("five")).unwrap();
        kept.set_notes(&key(3), 1, note("six")).unwrap();

        let mut kept = Kept::read(dir.clone());
        assert_eq!(kept.notes(&key(1), 2), note("five"));
        assert!(kept.notes(&key(1), 3).is_empty());
        assert!(kept.notes(&key(2), 2).is_empty());

        // They are sent, or a person removes the last one.
        kept.set_notes(&key(1), 2, Notes::default()).unwrap();
        let kept = Kept::read(dir);
        assert!(kept.notes(&key(1), 2).is_empty());
        assert_eq!(kept.notes(&key(3), 1), note("six"));
    }

    #[test]
    fn the_oldest_notes_are_forgotten_if_there_are_too_many() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        for task in 1..=MOST_DRAFTS as u64 + 1 {
            kept.set_notes(&key(task), 1, note("five")).unwrap();
        }
        assert!(kept.notes(&key(1), 1).is_empty());
        assert_eq!(kept.notes(&key(2), 1), note("five"));
    }

    fn reject(task: u64) -> About {
        About::Action {
            task: key(task),
            by: "Reject".to_owned(),
        }
    }

    #[test]
    fn a_text_that_was_not_sent_is_there_again_only_where_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(reject(1), Some(1), "", "五回に");

        let mut kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&reject(1), ""), "五回に");
        assert_eq!(kept.text(&reject(2), ""), "");
        assert_eq!(kept.text(&About::NewTask, ""), "");

        kept.set_text(reject(1), Some(1), "", "");
        assert_eq!(kept.text(&reject(1), ""), "");
    }

    #[test]
    fn a_reason_goes_on_behind_the_notes_that_were_written_since() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(
            reject(1),
            Some(1),
            "a.rs:1  one\n\n",
            "a.rs:1  one\n\nAnd faster.",
        );
        let now = "a.rs:1  one\na.rs:2  two\n\n";
        assert_eq!(kept.text(&reject(1), now), format!("{now}And faster."));
        // Without any change of the person, it is only the notes.
        kept.set_text(reject(1), Some(1), now, now);
        assert_eq!(kept.text(&reject(1), ""), "");
    }

    #[test]
    fn a_late_answer_takes_no_text_that_it_did_not_send() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(reject(1), Some(1), "", "Five");
        kept.set_text(reject(2), Some(1), "", "Five");
        kept.set_text(reject(1), Some(1), "", "Five, and faster");
        kept.sent_text(&reject(1), "Five");
        assert_eq!(kept.text(&reject(1), ""), "Five, and faster");

        kept.sent_text(&reject(1), "Five, and faster");
        let kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&reject(1), ""), "");
        assert_eq!(kept.text(&reject(2), ""), "Five");
    }

    #[test]
    fn a_text_about_an_earlier_run_is_known_until_it_is_written_anew() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(reject(1), Some(2), "", "Line 12");
        assert!(!kept.is_of_earlier_run(&reject(1), 2));
        assert!(kept.is_of_earlier_run(&reject(1), 3));

        kept.set_text(reject(1), Some(3), "", "Line 12 and 13");
        let mut kept = Kept::read(dir.path().to_owned());
        assert!(kept.is_of_earlier_run(&reject(1), 3));

        kept.set_text(reject(1), Some(3), "", "");
        kept.set_text(reject(1), Some(3), "", "Line 20");
        assert!(!kept.is_of_earlier_run(&reject(1), 3));
    }

    #[test]
    fn a_late_answer_takes_no_notes_that_it_did_not_send() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_notes(&key(1), 2, note("of the next run")).unwrap();
        kept.sent(&key(1), 1, &note("five"));
        assert_eq!(kept.notes(&key(1), 2), note("of the next run"));

        kept.sent(&key(1), 2, &note("before it was changed"));
        assert_eq!(kept.notes(&key(1), 2), note("of the next run"));
        kept.sent(&key(1), 2, &note("of the next run"));
        assert!(kept.notes(&key(1), 2).is_empty());
    }
}
