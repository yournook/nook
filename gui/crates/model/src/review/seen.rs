//! Which reasons the person has seen. Only this device knows it.

use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::process;

use serde::{Deserialize, Serialize};

use super::{Reason, ReasonId, Review};
use crate::snapshot::TaskKey;

/// What was seen of more tasks is forgotten, the oldest first.
const MOST_TASKS: usize = 500;

/// A reason counts as seen only in the run and for the commit that it was found in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Seen {
    /// The task that was looked at last is the last one.
    tasks: Vec<SeenOfTask>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SeenOfTask {
    task: TaskKey,
    run: u32,
    commit: Option<String>,
    reasons: BTreeSet<ReasonId>,
}

impl SeenOfTask {
    fn is_of(&self, task: &TaskKey, review: &Review) -> bool {
        self.task == *task && self.run == review.run && self.commit == review.commit
    }
}

impl Seen {
    #[must_use]
    pub fn has(&self, task: &TaskKey, review: &Review, reason: &Reason) -> bool {
        let mut tasks = self.tasks.iter();
        let seen = tasks.find(|it| it.is_of(task, review));
        seen.is_some_and(|it| it.reasons.contains(&reason.id))
    }

    /// As soon as its evidence is on the screen. Returns whether that is new, so that it has to be
    /// [written](Self::write).
    pub fn note(&mut self, task: &TaskKey, review: &Review, reason: &Reason) -> bool {
        if self.has(task, review, reason) {
            return false;
        }
        let before = self.tasks.iter().position(|it| it.task == *task);
        let before = before.map(|at| self.tasks.remove(at));
        let mut seen = before
            .filter(|it| it.is_of(task, review))
            .unwrap_or_else(|| SeenOfTask {
                task: task.clone(),
                run: review.run,
                commit: review.commit.clone(),
                reasons: BTreeSet::new(),
            });
        seen.reasons.insert(reason.id.clone());
        self.tasks.push(seen);
        let too_many = self.tasks.len().saturating_sub(MOST_TASKS);
        self.tasks.drain(..too_many);
        true
    }

    /// How many reasons of the task were not seen.
    #[must_use]
    pub fn left(&self, task: &TaskKey, review: &Review) -> usize {
        let reasons = review.reasons.iter();
        reasons.filter(|it| !self.has(task, review, it)).count()
    }

    /// Nothing was seen if the file is not there or cannot be read: to look once more does no harm.
    #[must_use]
    pub fn read(file: &Path) -> Self {
        let text = fs::read(file).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// Replaces the file in one step.
    pub fn write(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        let new = file.with_extension(format!("new-{}", process::id()));
        let text = serde_json::to_vec(self)?;
        let mut options = File::options();
        options.write(true).create(true).truncate(true).mode(0o600);
        options.open(&new)?.write_all(&text)?;
        fs::rename(&new, file)
    }
}
