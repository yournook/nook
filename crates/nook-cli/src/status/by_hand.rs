//! What the branch and the worktree of a task have that is not from its agent.

use nook_client::by_hand::{in_the_way, lost_commits, new_commits};
use nook_core::records::status::{TaskDetails, TaskReport};

use super::section;

/// What the branch has besides what Nook recorded, and how it is taken over.
pub(super) fn fact(task: &TaskReport) -> Option<String> {
    let found = task.by_hand.as_ref()?.describe();
    let id = task.id;
    Some(format!(
        "{found}, `nook task recheck {id}` runs the gates on it"
    ))
}

/// What comes first in the reason of a task, in the list. What an agent committed in a run that
/// failed is only in the details.
pub(super) fn note(task: &TaskReport) -> Option<String> {
    task.by_hand.as_ref()?.note()
}

/// The new commits, what is not committed, and the commits of the task that are not from its agent.
pub(super) fn sections(details: &TaskDetails) -> String {
    let mut text = String::new();
    if let Some(found) = &details.task.by_hand {
        let all = [
            new_commits(found, usize::MAX),
            lost_commits(found, usize::MAX),
        ];
        text += &lines("in the branch now", all.concat());
    }
    let now = details.worktree_now.as_ref().map_or_default(in_the_way);
    text += &lines("in the worktree now", now);
    let added = details.commits_by_hand.iter();
    let added = added.map(|commit| format!("{} {}", commit.line.describe(), commit.by.describe()));
    text + &lines(
        "commits that somebody added to those of the agent",
        added.collect(),
    )
}

fn lines(title: &str, lines: Vec<String>) -> String {
    let rows: Vec<_> = lines.into_iter().map(|line| [line]).collect();
    if rows.is_empty() {
        return String::new();
    }
    section(title, &rows)
}
