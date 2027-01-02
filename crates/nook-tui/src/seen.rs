//! At which reasons of a task a person has looked. The daemon keeps it, so that every window and
//! every device shows the same, see `docs/task-model.md#what-was-seen`.

use std::collections::BTreeSet;

use nook_protocol::protocol::Request;
use nook_protocol::reason::ReasonId;
use nook_protocol::task::TaskId;

use crate::app::App;
use crate::asker::{Ask, Then};
use crate::space::Space;

/// Those of one task.
pub(crate) type Looked = BTreeSet<ReasonId>;

/// What the daemon was told, and has not said yet: of which task and run.
pub(crate) type JustSeen = BTreeSet<(TaskId, u32, ReasonId)>;

impl Space {
    pub(crate) fn looked(&self, task: TaskId) -> Looked {
        let Some(overview) = self.live.task(task) else {
            return Looked::new();
        };
        let told = self.just_seen.iter();
        let told = told.filter(|(of, run, _)| (*of, *run) == (task, overview.runs));
        let told = told.map(|(.., reason)| reason);
        told.chain(&overview.seen_reasons).cloned().collect()
    }
}

impl App {
    /// As soon as the thing is on the screen: all reasons that are about it were seen. Nothing is
    /// said if the daemon refuses it: the task has run again, and then other reasons are there
    /// soon.
    pub(crate) fn note_looked(&mut self) {
        let space = self.spaces.shown_mut();
        let Some(details) = &self.details else {
            return;
        };
        let Some((run, reasons)) = details.shown_reasons() else {
            return;
        };
        let (task, looked) = (details.task, space.looked(details.task));
        let reasons = reasons.into_iter().filter(|it| !looked.contains(it));
        let mut reasons: Vec<ReasonId> = reasons.cloned().collect();
        // What was told about a run that is not there yet counts later.
        reasons.retain(|it| space.just_seen.insert((task, run, it.clone())));
        if reasons.is_empty() {
            return;
        }
        let project = details.project.clone();
        if self.ensure_same_version(&project).is_ok() {
            let request = Request::SeeReasons {
                project: project.name,
                task,
                run: Some(run),
                reasons,
            };
            let ask = Ask::daemon(project.machine, request, Then::Looked);
            self.asks.push(ask);
        }
    }
}

#[cfg(test)]
mod tests;
