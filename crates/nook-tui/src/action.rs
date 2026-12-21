//! What a person can do to a task.
//!
//! Which action a state allows is not decided here. Each action names its rows of
//! the transition table, and the table says in which states they are. Opening a pull
//! request, merging it, and closing it are not in the table, so `nook-core` is asked whether
//! there is something to push, to merge, or to close.

use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use nook_core::transition::{Trigger, transitions};
use ratatui::crossterm::event::KeyCode;

use crate::card::has_other_commits;
use crate::parts::Button;
use crate::theme::Hue;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Approve,
    Reject,
    Stop,
    /// Let the agent fix what is wrong with the task or its pull request.
    Fix,
    /// Run the agent again with the prompt of the task.
    Retry,
    Recheck,
    /// Push the branch and open a pull request, or push to the one that is open.
    PullRequest,
    /// Merge the pull request on GitHub.
    Merge,
    /// Close the pull request on GitHub without a merge.
    Close,
    Drop,
}

impl Action {
    /// In the order in which they are offered.
    pub(crate) const ALL: [Self; 10] = [
        Self::Approve,
        Self::Reject,
        Self::Stop,
        Self::Fix,
        Self::Retry,
        Self::Recheck,
        Self::PullRequest,
        Self::Merge,
        Self::Close,
        Self::Drop,
    ];

    /// What it does to a task, as the transition table calls it.
    fn triggers(self) -> &'static [Trigger] {
        match self {
            Self::Approve => &[Trigger::Approve],
            Self::Reject => &[Trigger::Reject],
            Self::Stop => &[Trigger::Interrupted],
            Self::Fix => &[Trigger::Fix],
            Self::Retry => &[Trigger::Retry],
            Self::Recheck => &[Trigger::Recheck],
            Self::PullRequest | Self::Merge | Self::Close => &[],
            Self::Drop => &[Trigger::Drop],
        }
    }

    /// Whether the transition table has this action for `state`.
    pub(crate) fn is_allowed_in(self, state: TaskState) -> bool {
        allows(state, self.triggers())
    }

    /// Whether the task allows it. One that the user rejected is not checked again,
    /// because the gates do not judge what the user decided.
    pub(crate) fn is_possible(self, overview: &TaskOverview) -> bool {
        match self {
            Self::PullRequest => overview.commit_to_push().is_ok(),
            Self::Merge => overview.pull_request_to_merge().is_ok(),
            Self::Close => overview.pull_request_to_close().is_ok(),
            Self::Fix => overview.can_be_fixed(),
            Self::Recheck if was_rejected(overview) => false,
            _ => self.is_allowed_in(overview.task.state),
        }
    }

    /// The actions that are shown for a task. The dialog of a fix leads to another run
    /// with the prompt of the task, which has the same key.
    pub(crate) fn offered(overview: &TaskOverview) -> Vec<Self> {
        let mut all = Self::ALL.to_vec();
        all.retain(|action| action.is_possible(overview));
        if all.contains(&Self::Fix) {
            all.retain(|action| *action != Self::Retry);
        }
        all
    }

    /// What `key` does to a task, or would do if the task allowed it.
    pub(crate) fn of_key(key: char, overview: Option<&TaskOverview>) -> Option<Self> {
        let mut of_key = Self::ALL.to_vec();
        of_key.retain(|action| action.key() == key);
        let mut possible = of_key.iter().copied();
        possible
            .find(|action| overview.is_some_and(|overview| action.is_possible(overview)))
            .or(of_key.last().copied())
    }

    /// The key, as it is shown.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Approve => "a",
            Self::Reject => "r",
            Self::Stop => "s",
            Self::Fix | Self::Retry => "t",
            Self::Recheck => "c",
            Self::PullRequest => "p",
            Self::Merge => "m",
            Self::Close => "X",
            Self::Drop => "D",
        }
    }

    pub(crate) fn key(self) -> char {
        self.label().chars().next().unwrap_or_default()
    }

    /// One word for it, which is also its command after `:`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Stop => "stop",
            Self::Fix => "fix",
            Self::Retry => "retry",
            Self::Recheck => "recheck",
            Self::PullRequest => "pr",
            Self::Merge => "merge",
            // Closing alone could mean the details.
            Self::Close => "close-pr",
            Self::Drop => "drop",
        }
    }

    /// A small button for it.
    pub(crate) fn button(self) -> Button {
        let name = match self {
            Self::PullRequest => "pull request",
            Self::Close => "close PR",
            _ => self.name(),
        };
        Button::new(KeyCode::Char(self.key()), self.label(), name)
    }

    /// The button for a merge that is not possible now, if the task has an open pull
    /// request. Its key says why. The small one has to fit beside the others in 80 columns.
    pub(crate) fn merge_that_waits(overview: &TaskOverview, is_small: bool) -> Option<Button> {
        let waits = Self::Close.is_possible(overview) && !Self::Merge.is_possible(overview);
        let name = if is_small {
            "no merge"
        } else if has_other_commits(overview) {
            // Nook does not merge them later either.
            "Merge, not here"
        } else {
            "Merge, not yet"
        };
        let key = KeyCode::Char(Self::Merge.key());
        waits.then(|| Button::new(key, Self::Merge.label(), name).dimmed())
    }

    /// What is said of a task that it cannot be, or of its pull request that it was not.
    pub(crate) fn done(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Reject => "rejected",
            Self::Stop => "stopped",
            Self::Fix => "fixed",
            Self::Retry => "run again",
            Self::Recheck => "checked again",
            Self::PullRequest => "put into a pull request",
            Self::Merge => "merged",
            Self::Close => "closed",
            Self::Drop => "dropped",
        }
    }

    /// The color of its dialog and of its large button.
    pub(crate) fn hue(self) -> Hue {
        match self {
            Self::Approve | Self::PullRequest | Self::Merge => Hue::Green,
            Self::Reject | Self::Stop | Self::Close | Self::Drop => Hue::Red,
            Self::Fix | Self::Retry | Self::Recheck => Hue::Blue,
        }
    }
}

/// Whether the transition table has a row for `state` and one of `triggers`.
pub(crate) fn allows(state: TaskState, triggers: &[Trigger]) -> bool {
    transitions().any(|(from, trigger, _)| from == Some(state) && triggers.contains(&trigger))
}

/// Whether the user rejected the task and nothing happened since.
pub(crate) fn was_rejected(overview: &TaskOverview) -> bool {
    overview.task.state == TaskState::Failed
        && overview.previous_state == Some(TaskState::NeedsReview)
}

/// Whether dropping the task only cancels it, because it has never run. One that
/// waits to run again has a worktree.
pub(crate) fn is_cancelled_by_dropping(overview: &TaskOverview) -> bool {
    overview.task.state == TaskState::Queued && overview.previous_state.is_none()
}

#[cfg(test)]
mod tests {
    use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState};
    use nook_core::task::TaskState;
    use nook_core::transition::{Trigger, transitions};
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::Action;
    use crate::app::{App, Bottom};
    use crate::asker::Ask;
    use crate::fixtures::{
        app, github, in_state, named, open, put, render, results, states, task, with_check,
        with_status,
    };
    use crate::form::Purpose;
    use crate::theme::Scheme;

    /// The key of what a person can do, and what it is in the transition table.
    const TRIGGERS: [(char, &[Trigger]); 6] = [
        ('a', &[Trigger::Approve]),
        ('r', &[Trigger::Reject]),
        ('s', &[Trigger::Interrupted]),
        ('t', &[Trigger::Retry]),
        ('c', &[Trigger::Recheck]),
        ('D', &[Trigger::Drop]),
    ];

    /// The keys of `TRIGGERS`, and those for a pull request: one is allowed where there is
    /// something to push, and the others where one is open.
    const KEYS: [char; 9] = ['a', 'r', 's', 't', 'c', 'p', 'm', 'X', 'D'];

    /// The details of a task in `state`, also of one that is not on the board.
    fn details_in(state: TaskState) -> App {
        let overview = task(1, TaskState::Running, "", 1);
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        open(&mut app, results(&overview), &named);
        put(&mut app, task(1, state, "why", 1));
        app
    }

    #[test]
    fn every_state_offers_what_the_transition_table_allows_and_nothing_else() {
        for state in states() {
            let in_the_table = |key| {
                let triggers = TRIGGERS.into_iter().find(|(known, _)| *known == key);
                triggers.is_some_and(|(_, triggers)| {
                    transitions().any(|(from, trigger, _)| {
                        from == Some(state) && triggers.contains(&trigger)
                    })
                })
            };
            let mut allowed = KEYS.to_vec();
            allowed.retain(|&key| match key {
                'p' => state == TaskState::Passed,
                _ => in_the_table(key),
            });
            let mut by_key = Vec::new();
            for key in KEYS {
                let mut app = details_in(state);
                app.event(Event::Key(KeyCode::Char(key).into()));
                if app.form.is_some() {
                    by_key.push(key);
                } else {
                    assert!(matches!(app.bottom, Bottom::Wrong(_)), "{state}: {key}");
                }
            }
            assert_eq!(by_key, allowed, "{state}");

            let mut app = details_in(state);
            let overview = app.spaces.shown().live.tasks().next().unwrap();
            let offered = Action::offered(overview).into_iter().map(Action::key);
            assert_eq!(offered.collect::<Vec<_>>(), allowed, "{state}");
            render(&mut app, 120, 34);
            let buttons = app.hits.buttons.iter();
            let mut buttons: Vec<char> = buttons
                .filter_map(|(_, key)| key.code.as_char())
                .filter(|key| KEYS.contains(key))
                .collect();
            buttons.sort_by_key(|key| KEYS.iter().position(|known| known == key));
            assert_eq!(buttons, allowed, "the buttons in {state}");
        }
    }

    #[test]
    fn an_open_pull_request_can_be_closed_and_also_merged_once_it_is_ready() {
        let running = with_check(github(), "lint", PullRequestCheckOutcome::Running);
        let failed = with_check(github(), "lint", PullRequestCheckOutcome::Failed);
        let closed = in_state(github(), PullRequestState::Closed);
        for (status, keys) in [
            (github(), "mXD"),
            (running, "XD"),
            (failed, "tXD"),
            (closed, "tpD"),
        ] {
            let shown = format!("{status:?}");
            let offered = Action::offered(&with_status(1, status, 1)).into_iter();
            let offered: String = offered.map(Action::key).collect();
            assert_eq!(offered, keys, "{shown}");
        }
    }

    #[test]
    fn a_rejected_task_can_run_again_but_is_not_checked_again() {
        let mut rejected = task(1, TaskState::Failed, "The limit has to stay", 1);
        rejected.previous_state = Some(TaskState::NeedsReview);
        let mut app = app(Scheme::Plain, vec![rejected]);
        render(&mut app, 120, 34);

        app.event(Event::Key(KeyCode::Char('c').into()));
        assert!(app.form.is_none());
        assert_eq!(
            app.bottom,
            Bottom::Wrong("You rejected task 1, so it cannot be checked again.".to_owned())
        );

        app.event(Event::Key(KeyCode::Char('t').into()));
        let form = app.form.as_ref().unwrap();
        assert!(matches!(form.purpose, Purpose::Act(Action::Retry, _)));
        assert_eq!(
            form.text.text(),
            "The last attempt was rejected: The limit has to stay"
        );
        assert!(matches!(app.asks[..], [Ask::Agents { .. }]));
    }
}
