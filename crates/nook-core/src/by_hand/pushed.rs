//! Whether a person has pushed what the branch of a task has, so that its gates run by themselves.
//!
//! A commit alone starts nothing, because people commit in several steps. A push says that the work
//! is done. Nook hears of it from the refs in `refs/remotes`, which a push from this computer moves,
//! or from GitHub, when it follows the pull request.
//!
//! Nook pushes only commits that it has recorded. So a commit that it recorded before starts nothing,
//! whoever pushed it, and one push starts the gates once. A run that ended before it recorded the
//! commit had no gate, so the push can start [a few more](History::had_gates).

use super::{ByHand, CommitBy};
use crate::pull_request::PullRequestState;
use crate::task::history::History;
use crate::task::{Task, TaskState};

/// Whether the gates of `task` with this `history` start by themselves on what its branch has.
/// `on_remote` is the commit of the branch in `refs/remotes`, if there is one. This is the only
/// place that decides that.
pub(crate) fn starts_gates(task: &Task, history: &History, on_remote: Option<&str>) -> bool {
    // It is only there while the task can take it over.
    let Some(found) = task.by_hand.as_deref() else {
        return false;
    };
    is_on_github(task, history, &found.commit, on_remote)
        && !history.had_gates.contains(&found.commit)
        && found.is_for_gates(history.checked_a_person())
}

/// The new commit of `task` if it is worth to read the history and ask whether it
/// [starts the gates](starts_gates). Otherwise it does not.
pub(crate) fn may_start_gates<'a>(task: &'a Task, on_remote: Option<&str>) -> Option<&'a str> {
    let found = task.by_hand.as_deref()?;
    let may = found.is_for_gates(true) && seems_pushed(task, &found.commit, on_remote);
    may.then_some(&found.commit)
}

/// Whether Git or GitHub named `commit` as that of the branch of `task` on GitHub, and its pull request
/// is not closed or merged: then the rules for that come first.
fn seems_pushed(task: &Task, commit: &str, on_remote: Option<&str>) -> bool {
    let is_on_remote = on_remote == Some(commit);
    task.pull_request_status
        .as_ref()
        .map_or(is_on_remote, |status| {
            status.state == PullRequestState::Open && (is_on_remote || status.commit == commit)
        })
}

/// Whether the branch of `task` on GitHub is at `commit`, as far as Nook knows, with the same
/// exception.
fn is_on_github(task: &Task, history: &History, commit: &str, on_remote: Option<&str>) -> bool {
    // GitHub is asked once in a while, so it can have named the commit from before the push. Any
    // other one is from somebody else, who pushed later.
    let status = task.pull_request_status.as_ref();
    seems_pushed(task, commit, on_remote)
        && status
            .is_none_or(|status| status.commit == commit || is_known(task, history, &status.commit))
}

/// Whether `commit` is one that `task` has or had, here or in its pull request.
fn is_known(task: &Task, history: &History, commit: &str) -> bool {
    let pushed = task.pull_request.iter().map(|it| &it.commit);
    let new = task.by_hand.iter().flat_map(|found| &found.commits);
    let mut others = pushed.chain(new.map(|new| &new.line.hash));
    history.had_gates.contains(commit) || others.any(|known| known == commit)
}

/// The commit of `task` that passed and that is on GitHub, if its pull request, as Nook knows it,
/// does not have it. So a person has pushed it.
pub(crate) fn to_follow<'a>(
    task: &'a Task,
    history: &History,
    on_remote: Option<&str>,
) -> Option<&'a str> {
    lacks_passed_commit(task).filter(|commit| is_on_github(task, history, commit, on_remote))
}

/// The passed commit of `task` if it is worth to read the history and ask whether it is one
/// [to follow](to_follow). Otherwise it is not.
pub(crate) fn may_be_to_follow<'a>(task: &'a Task, on_remote: Option<&str>) -> Option<&'a str> {
    lacks_passed_commit(task).filter(|commit| seems_pushed(task, commit, on_remote))
}

/// The commit of `task` that passed, if no pull request is known to have it. It can be one that Nook
/// could not push.
pub(crate) fn lacks_passed_commit(task: &Task) -> Option<&str> {
    let has = task.pull_request.as_ref().map(|it| it.commit.as_str());
    let commit = task.commit.as_deref();
    commit.filter(|_| task.state == TaskState::Passed && commit != has)
}

impl ByHand {
    /// Whether all of it is the work of a person and nothing is lost with it. If `after_a_person`,
    /// what came while the last run was on is taken for theirs too: it had only gates, on their
    /// commits. That is so once, because such commits are not known to be theirs in the next run. So
    /// a gate that commits and pushes does not start the gates without end.
    fn is_for_gates(&self, after_a_person: bool) -> bool {
        let is_theirs = |by| match by {
            CommitBy::Person => true,
            CommitBy::Unknown => after_a_person,
            CommitBy::Agent => false,
        };
        let are_named = self.count > 0 && self.commits.len() == self.count;
        !self.is_rewritten() && are_named && self.commits.iter().all(|new| is_theirs(new.by))
    }
}

#[cfg(test)]
mod tests;
