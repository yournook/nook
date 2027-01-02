//! What may be done with a task, as far as the task alone says it. What also needs its history or
//! its settings, only the daemon knows, and it says so with [what helps](crate::cause).

use nook_words::say;

use super::{Task, TaskState};
use crate::cause::ActionKind;
use crate::pull_request::HoldChange;
use crate::transition::{Trigger, allows};

impl Task {
    #[must_use]
    pub fn can_change_hold(&self, change: HoldChange) -> bool {
        self.merger().is_some_and(|it| it.can == Some(change))
    }

    /// A task that a person rejected is not checked again, because the gates do not judge what a
    /// person decided.
    #[must_use]
    pub fn allows(&self, kind: ActionKind) -> bool {
        let now = |trigger| allows(self.state, trigger);
        // The table knows the state now, and not the one before a conversation could not go on.
        let judged = |trigger| self.rejection().is_none() && allows(self.verdict_state(), trigger);
        match kind {
            ActionKind::Attach => self.waits_for_user(),
            ActionKind::Approve => now(Trigger::Approve),
            ActionKind::Reject => now(Trigger::Reject),
            ActionKind::Fix => self.can_be_fixed(),
            ActionKind::Resume => now(Trigger::Resume),
            ActionKind::Retry => now(Trigger::Retry),
            ActionKind::Recheck | ActionKind::MoreTime => {
                // What a Passed task is was said about other commits then.
                let is_open = self.verdict_state() != TaskState::Passed;
                self.by_hand.is_some() || is_open && judged(Trigger::Recheck)
            }
            ActionKind::Update => self.may_need_update() && judged(Trigger::Update),
            ActionKind::OpenPullRequest => self.commit_to_push().is_ok(),
            ActionKind::Merge => self.pull_request_to_merge().is_ok(),
            ActionKind::LetNookMerge => {
                let merger = self.merger();
                merger.is_some_and(|it| it.can == Some(HoldChange::Release))
            }
            ActionKind::Change => self.state.is_pending(),
            ActionKind::Clean => now(Trigger::Clean),
            ActionKind::Drop => now(Trigger::Drop),
            // They are not about this task alone.
            ActionKind::CorrectOther
            | ActionKind::CorrectSettings
            | ActionKind::Wait
            | ActionKind::OnGitHub => true,
        }
    }

    #[must_use]
    pub fn is_talking(&self) -> bool {
        self.interactive && self.state == TaskState::Running
    }

    /// Also before the agent of a conversation runs.
    #[must_use]
    pub fn has_open_talk(&self) -> bool {
        let is_before = self.state.is_pending() || self.state == TaskState::Preparing;
        self.interactive && is_before || self.is_talking()
    }

    /// One whose worktree was never ready has nothing to talk about.
    #[must_use]
    pub fn can_start_talk(&self) -> bool {
        allows(self.state, Trigger::Talk) && !self.is_bare()
    }

    /// Why it has no worktree for a terminal of a person. Of any other task, only the daemon knows
    /// whether it has one, and says so.
    #[must_use]
    pub fn why_no_terminal(&self) -> Option<String> {
        if self.has_terminal {
            return None;
        }
        if self.state.is_closed() {
            return Some(say!(
                "Task {task} is closed, so it has no worktree anymore.",
                task = self.id
            ));
        }
        self.never_ran().then(|| {
            say!(
                "Task {task} has no worktree yet. Open the terminal once its agent has started.",
                task = self.id
            )
        })
    }

    fn is_bare(&self) -> bool {
        (self.previous_state, self.state) == (Some(TaskState::Preparing), TaskState::Error)
    }
}

#[cfg(test)]
mod tests;
