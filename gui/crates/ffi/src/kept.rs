//! What only this device knows of a computer: which reasons were seen, and the notes that were not
//! sent yet.

use std::fs;
use std::io::{self, Write as _};
use std::path::PathBuf;

use nook_app_model::TaskKey;
use nook_app_model::notes::Notes;
use nook_app_model::review::Seen;
use serde::{Deserialize, Serialize};

/// The oldest ones are forgotten.
const MOST_DRAFTS: usize = 100;

pub(crate) struct Kept {
    dir: PathBuf,
    pub(crate) seen: Seen,
    drafts: Vec<Draft>,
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
        Self {
            dir,
            seen,
            drafts: serde_json::from_slice(&drafts).unwrap_or_default(),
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
        fs::create_dir_all(&self.dir)?;
        let new = self.dir.join("notes.new");
        fs::File::create(&new)?.write_all(&serde_json::to_vec(&self.drafts)?)?;
        fs::rename(new, self.dir.join("notes.json"))
    }

    /// It does no harm if it cannot be written: the person looks once more.
    pub(crate) fn write_seen(&self) {
        let _ = self.seen.write(&self.dir.join("seen.json"));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use nook_app_model::notes::Side;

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
}
