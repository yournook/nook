//! What a person can do to a task.
//!
//! Which action a state allows is not decided here. Each action names its rows of
//! the transition table, and the table says in which states they are. Opening a pull
//! request changes no state, so `nook-core` is asked whether there is something to push.

use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use nook_core::transition::{Trigger, transitions};
use ratatui::crossterm::event::KeyCode;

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
    Drop,
}

impl Action {
    /// In the order in which they are offered.
    pub(crate) const ALL: [Self; 8] = [
        Self::Approve,
        Self::Reject,
        Self::Stop,
        Self::Fix,
        Self::Retry,
        Self::Recheck,
        Self::PullRequest,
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
            Self::PullRequest => &[],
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
            Self::Drop => "drop",
        }
    }

    /// A small button for it.
    pub(crate) fn button(self) -> Button {
        let name = match self {
            Self::PullRequest => "pull request",
            _ => self.name(),
        };
        Button::new(KeyCode::Char(self.key()), self.label(), name)
    }

    /// What is said of a task that it cannot be.
    pub(crate) fn done(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Reject => "rejected",
            Self::Stop => "stopped",
            Self::Fix => "fixed",
            Self::Retry => "run again",
            Self::Recheck => "checked again",
            Self::PullRequest => "put into a pull request",
            Self::Drop => "dropped",
        }
    }

    /// The color of its dialog and of its large button.
    pub(crate) fn hue(self) -> Hue {
        match self {
            Self::Approve | Self::PullRequest => Hue::Green,
            Self::Reject | Self::Stop | Self::Drop => Hue::Red,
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
    use nook_core::task::TaskState;
    use nook_core::transition::{Trigger, transitions};
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::Action;
    use crate::app::{App, Bottom};
    use crate::asker::Ask;
    use crate::fixtures::{app, named, open, put, render, results, states, task};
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

    /// The keys of `TRIGGERS`, and the one for a pull request, which is allowed where
    /// there is something to push.
    const KEYS: [char; 7] = ['a', 'r', 's', 't', 'c', 'p', 'D'];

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
            "Task number 1\nwith a second line\n\nThe last attempt was rejected: The limit has to stay"
        );
        assert!(matches!(app.asks[..], [Ask::Agents { .. }]));
    }
}
