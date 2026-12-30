//! The commits that a person added to the branch of a task: what the card says about them, and the
//! dialog that takes them over.

use nook_client::by_hand::{DECIDED_BEFORE, in_the_way, lost_commits, new_commits};
use nook_protocol::by_hand::{ByHand, WorktreeNow};
use nook_protocol::task::Task;

use crate::action::Action;
use crate::app::App;
use crate::form::{Form, Known, Purpose};
use crate::theme::Hue;

/// How many new commits the dialog names. The details name more.
const MOST_NEW: usize = 4;

/// How many commits that the task would lose the dialog names.
const MOST_LOST: usize = 3;

/// What comes next for a task whose branch has new commits, for [`fill`](crate::keys::fill).
pub(crate) const NEXT: &str = "<recheck> runs the gates on the new commits";

const ONCE_MORE: &str = "The task loses the commits above. Press enter once more to go on.";

/// What only the dialog of a recheck has.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForTakeOver {
    /// The commit of the branch that the dialog named when it was drawn last.
    pub(crate) drawn: Option<String>,
    /// The one with which the user agreed to lose others.
    agreed: Option<String>,
}

/// What a card says first. What an agent committed in a run that failed is only in the details.
pub(crate) fn note(overview: &Task) -> Option<String> {
    overview.by_hand.as_ref()?.note()
}

pub(crate) fn title(overview: &Task) -> String {
    format!("Check task {} as its branch is now?", overview.id)
}

/// What the dialog says, each line with its color.
pub(crate) fn says(found: &ByHand, now: Option<&WorktreeNow>) -> Vec<(String, Hue)> {
    let of = |lines: Vec<String>, hue| lines.into_iter().map(move |line| (line, hue));
    let mut says: Vec<_> = of(new_commits(found, MOST_NEW), Hue::Text).collect();
    says.extend(of(lost_commits(found, MOST_LOST), Hue::Red));
    says.push((String::new(), Hue::Text));
    let then = "The gates run on the branch as it is. The agent does not run.";
    says.push((then.to_owned(), Hue::Text));
    says.push((DECIDED_BEFORE.to_owned(), Hue::Dim));
    says.extend(of(now.map_or_default(in_the_way), Hue::Red));
    says
}

impl App {
    /// The commit that the dialog `form` names now, if it is to take over what a branch has.
    pub(crate) fn takes_over(&self, form: &Form) -> Option<&ByHand> {
        let Purpose::Act(Action::Recheck, task) = form.purpose else {
            return None;
        };
        let overview = self.spaces.shown().live.task(task)?;
        overview.by_hand.as_deref().filter(|_| !form.more_time)
    }

    /// What the worktree of the task of `form` has besides its commits, as it was read last.
    pub(crate) fn worktree_now(&self, form: &Form) -> Option<&WorktreeNow> {
        match self.known(form.task()?) {
            Known::Results(results) => results.details.worktree_now.as_ref(),
            Known::Reading | Known::Failed(_) => None,
        }
    }

    /// The question that the user has to answer with another `enter` before the task loses the
    /// commits that `form` names, unless they did.
    pub(crate) fn asks_once_more(&self, form: &mut Form) -> Option<String> {
        let found = { self.takes_over(form) }.filter(|found| found.is_rewritten())?;
        let commit = Some(&found.commit);
        // What is not drawn yet was not agreed with either.
        if form.take_over.agreed.as_ref() == commit || form.take_over.drawn.as_ref() != commit {
            return None;
        }
        form.take_over.agreed = commit.cloned();
        Some(ONCE_MORE.to_owned())
    }
}
