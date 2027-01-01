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
