//! What a person can do to a task.
//!
//! Which action a state allows is not decided here. Each action names its rows of
//! the transition table, and the table says in which states they are. Opening a pull
//! request, merging it, closing it, and changing when a task starts are not in the table, so
//! `nook-core` is asked whether there is something to push, to merge, to close, or to change. The
//! same is true for the text of a task that no agent works on yet.

use nook_core::task::{Task, TaskState};
use nook_core::transition::{Trigger, transitions};
use ratatui::crossterm::event::KeyCode;

use crate::card::has_other_commits;
use crate::parts::Button;
use crate::prompt_form;
use crate::theme::Hue;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Approve,
    Reject,
    Stop,
    /// Change the priority of a task that has not started, and what it waits for.
    Change,
    /// Let the agent fix what is wrong with the task or its pull request.
    Fix,
    /// Run the checks of its pull request on GitHub again that did not succeed.
    RerunCi,
    /// Let the agent go on in its last conversation, or retry if it cannot.
    Resume,
    /// Run the agent again in a new conversation.
    Retry,
    /// Change what a task is asked that has not started, or add to what its next automatic retry
    /// is told.
    Prompt,
    /// Keep Nook from resuming it by itself once a usage limit is over.
    NoResume,
    /// Bring in what the tasks that it needs have now, and run the gates again.
    Update,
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
    pub(crate) const ALL: [Self; 16] = [
        Self::Approve,
        Self::Reject,
        Self::Stop,
        Self::Change,
        Self::Fix,
        Self::RerunCi,
        Self::Resume,
        Self::Retry,
        Self::Prompt,
        Self::NoResume,
        Self::Update,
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
            Self::Resume => &[Trigger::Resume],
            Self::Retry => &[Trigger::Retry],
            Self::Update => &[Trigger::Update],
            Self::Recheck => &[Trigger::Recheck],
            Self::Change
            | Self::RerunCi
            | Self::Prompt
            | Self::NoResume
            | Self::PullRequest
            | Self::Merge
            | Self::Close => &[],
            Self::Drop => &[Trigger::Drop],
        }
    }

    /// Whether the transition table has this action for `state`.
    pub(crate) fn is_allowed_in(self, state: TaskState) -> bool {
        allows(state, self.triggers())
    }

    /// Whether the task allows it. One that the user rejected is not checked again,
    /// because the gates do not judge what the user decided.
    pub(crate) fn is_possible(self, overview: &Task) -> bool {
        match self {
            Self::Change => overview.state.is_pending(),
            Self::Prompt => overview.prompt_edit().is_some(),
            Self::NoResume => overview.can_decline_resume(),
            Self::PullRequest => overview.commit_to_push().is_ok(),
            Self::Merge => overview.pull_request_to_merge().is_ok(),
            Self::Close => overview.pull_request_to_close().is_ok(),
            Self::Fix => overview.can_be_fixed(),
            Self::RerunCi => overview.checks_to_run_again().is_ok(),
            Self::Recheck | Self::Update if overview.rejection().is_some() => false,
            // The table knows the state now, and not the one before a conversation could not
            // go on.
            Self::Recheck | Self::Update if !self.is_allowed_in(overview.verdict_state()) => false,
            Self::Update if !overview.may_need_update() => false,
            _ => self.is_allowed_in(overview.state),
        }
    }

    /// The actions that are shown for a task.
    pub(crate) fn offered(overview: &Task) -> Vec<Self> {
        let mut all = Self::ALL.to_vec();
        all.retain(|action| action.is_possible(overview));
        if all.contains(&Self::RerunCi) {
            // They have the same key, and the dialog of the first leads to the other.
            all.retain(|action| *action != Self::Recheck);
        }
        let both = [Self::Fix, Self::RerunCi];
        if overview.runs_ci_again_first()
            && let Some(fix) = all.windows(2).position(|two| two == both)
        {
            all.swap(fix, fix + 1);
        }
        if Self::Resume.is_beside_a_decision(overview) {
            // In 80 columns the last ones have no room, and what decides about the result needs it.
            all.retain(|action| *action != Self::Resume);
            all.push(Self::Resume);
        }
        all
    }

    /// Whether this is a resume of a task that has a result to decide about, such as one that
    /// passed. It is one of the things that are done less often then.
    pub(crate) fn is_beside_a_decision(self, overview: &Task) -> bool {
        self == Self::Resume && self.is_possible(overview) && !Self::Retry.is_possible(overview)
    }

    /// What `key` does to the task `overview`, or would do if the task allowed it. The checks
    /// on GitHub and the gates run again with the same key. The gates of a task that passed
    /// never do, so it says what there is to say about the checks. What stops a task that works
    /// also stops the plan to resume one.
    pub(crate) fn of_key(key: char, overview: Option<&Task>) -> Option<Self> {
        let action = Self::ALL.into_iter().find(|action| action.key() == key)?;
        if action == Self::Stop && overview.is_some_and(|it| Self::NoResume.is_possible(it)) {
            return Some(Self::NoResume);
        }
        let is_about_ci = |overview: &Task| {
            Self::RerunCi.is_possible(overview)
                || overview.state == TaskState::Passed && overview.pull_request.is_some()
        };
        let is_about_gates = action == Self::RerunCi && !overview.is_some_and(is_about_ci);
        Some(if is_about_gates {
            Self::Recheck
        } else {
            action
        })
    }

    /// The key, as it is shown.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Approve => "a",
            Self::Reject => "r",
            // No task has both.
            Self::Stop | Self::NoResume => "s",
            Self::Change => "C",
            Self::Fix => "f",
            Self::Resume => "t",
            Self::Retry => "T",
            // `e` shows the other output of a log.
            Self::Prompt => "E",
            Self::Update => "U",
            Self::RerunCi | Self::Recheck => "c",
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
            Self::Change => "change",
            Self::Fix => "fix",
            Self::RerunCi => "rerun-ci",
            Self::Resume => "resume",
            Self::Retry => "retry",
            Self::Prompt => "prompt",
            Self::NoResume => "no-resume",
            Self::Update => "update",
            Self::Recheck => "recheck",
            Self::PullRequest => "pr",
            Self::Merge => "merge",
            // Closing alone could mean the details.
            Self::Close => "close-pr",
            Self::Drop => "drop",
        }
    }

    /// A small button for it, for the task `overview`.
    pub(crate) fn button(self, overview: &Task) -> Button {
        let name = match self {
            Self::RerunCi => "run CI again",
            Self::Prompt => prompt_form::verb(overview.prompt_edit()),
            Self::NoResume => "no resume",
            Self::PullRequest => "pull request",
            Self::Close => "close PR",
            _ => self.name(),
        };
        Button::new(KeyCode::Char(self.key()), self.label(), name)
    }

    /// The button for a merge that is not possible now, if the task has an open pull
    /// request. Its key says why. The small one has to fit beside the others in 80 columns.
    pub(crate) fn merge_that_waits(overview: &Task, is_small: bool) -> Option<Button> {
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
            Self::Change => "changed",
            Self::Fix => "fixed",
            Self::RerunCi => "run again on GitHub",
            Self::Resume => "resumed",
            Self::Retry => "run again",
            Self::Prompt => "given your text",
            Self::NoResume => "kept from resuming",
            Self::Update => "updated",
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
            Self::Reject | Self::Stop | Self::NoResume | Self::Close | Self::Drop => Hue::Red,
            Self::Change
            | Self::Fix
            | Self::RerunCi
            | Self::Resume
            | Self::Retry
            | Self::Prompt
            | Self::Update
            | Self::Recheck => Hue::Blue,
        }
    }
}

/// Whether the transition table has a row for `state` and one of `triggers`.
pub(crate) fn allows(state: TaskState, triggers: &[Trigger]) -> bool {
    transitions().any(|(from, trigger, _)| from == Some(state) && triggers.contains(&trigger))
}

#[cfg(test)]
mod tests {
    use crate::fixtures::answers::Asked;
    use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState};
    use nook_core::task::{BeforeResume, Task, TaskState};
    use nook_core::transition::{Trigger, transitions};
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::Action;
    use crate::app::{App, Bottom};

    use crate::fixtures::*;
    use crate::form::Purpose;
    use crate::theme::Scheme;

    /// The key of what a person can do, and what it is in the transition table.
    const TRIGGERS: [(char, &[Trigger]); 7] = [
        ('a', &[Trigger::Approve]),
        ('r', &[Trigger::Reject]),
        ('s', &[Trigger::Interrupted]),
        ('t', &[Trigger::Resume]),
        ('T', &[Trigger::Retry]),
        ('c', &[Trigger::Recheck]),
        ('D', &[Trigger::Drop]),
    ];

    /// The keys of `TRIGGERS`, and those for a pull request: one is allowed where there is
    /// something to push, and the others where one is open. `C` and `E` are for a task that has
    /// not started, and `f` for one that failed.
    const KEYS: [char; 13] = [
        'a', 'r', 's', 'C', 'f', 't', 'T', 'E', 'c', 'p', 'm', 'X', 'D',
    ];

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
        let place = |key: &char| KEYS.iter().position(|known| known == key);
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
                'C' | 'E' => matches!(state, TaskState::Waiting | TaskState::Queued),
                'f' => state == TaskState::Failed,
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
            let mut offered: Vec<char> = offered.collect();
            if matches!(state, TaskState::NeedsReview | TaskState::Passed) {
                // Only here is `t` among what is done less often.
                assert!(offered.ends_with(&['D', 't']), "{state}: {offered:?}");
            } else {
                assert!(offered.is_sorted_by_key(place), "{state}: {offered:?}");
            }
            offered.sort_by_key(place);
            assert_eq!(offered, allowed, "{state}");
            render(&mut app, 120, 34);
            let buttons = app.hits.buttons().into_iter();
            let mut buttons: Vec<char> = buttons
                .filter_map(|(_, key)| key.code.as_char())
                .filter(|key| KEYS.contains(key))
                .collect();
            buttons.sort_by_key(place);
            assert_eq!(buttons, allowed, "the buttons in {state}");
        }
    }

    #[test]
    fn an_open_pull_request_can_be_closed_and_also_merged_once_it_is_ready() {
        let running = with_check(github(), "lint", PullRequestCheckOutcome::Running);
        let failed = with_check(github(), "lint", PullRequestCheckOutcome::Failed);
        let closed = in_state(github(), PullRequestState::Closed);
        for (status, keys) in [
            (github(), "mXDt"),
            (running, "XDt"),
            (failed, "fXDt"),
            (closed, "fpDt"),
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

        app.event(Event::Key(KeyCode::Char('T').into()));
        let form = app.form.as_ref().unwrap();
        assert!(matches!(form.purpose, Purpose::Act(Action::Retry, _)));
        assert_eq!(
            form.text.text(),
            "The last attempt was rejected: The limit has to stay"
        );
        assert!(matches!(answers::all(&app.asks)[..], [(_, Asked::Agents)]));
    }

    /// A task whose conversation could not go on when the user resumed it from `state`.
    fn lost(state: TaskState, previous: TaskState) -> Task {
        Task {
            previous_state: Some(TaskState::Running),
            before_resume: Some(Box::new(BeforeResume {
                state,
                reason: "The limit has to stay".to_owned(),
                previous_state: Some(previous),
            })),
            checks_passed: Some(true),
            ..task(1, TaskState::Failed, "The conversation is gone", 1)
        }
    }

    #[test]
    fn a_rejected_task_stays_rejected_when_its_conversation_is_gone() {
        let rejected = lost(TaskState::Failed, TaskState::NeedsReview);
        let mut app = app(Scheme::Plain, vec![rejected]);
        let board = text(&render(&mut app, 120, 34));
        assert!(board.contains("The conversation is gone"), "{board}");

        app.event(Event::Key(KeyCode::Char('c').into()));
        assert_eq!(
            app.bottom,
            Bottom::Wrong("You rejected task 1, so it cannot be checked again.".to_owned())
        );
        app.event(Event::Key(KeyCode::Char('T').into()));
        let form = app.form.as_ref().unwrap();
        assert!(matches!(form.purpose, Purpose::Act(Action::Retry, _)));
        assert_eq!(
            form.text.text(),
            "The last attempt was rejected: The limit has to stay"
        );
    }

    #[test]
    fn a_task_whose_conversation_is_gone_is_checked_again_only_if_it_could_be_before() {
        use TaskState::{Dropped, Error, NeedsReview, Passed, Running, Verifying};
        for (state, previous, can) in [
            (NeedsReview, Verifying, true),
            (Error, Running, true),
            (Passed, Verifying, false),
            (Dropped, Passed, false),
        ] {
            let mut app = app(Scheme::Plain, vec![lost(state, previous)]);
            render(&mut app, 120, 34);
            app.event(Event::Key(KeyCode::Char('c').into()));
            assert_eq!(app.form.is_some(), can, "{state}");
            if !can {
                let why = format!(
                    "Task 1 was {state} before its conversation could not go on, so it cannot be \
                     checked again."
                );
                assert_eq!(app.bottom, Bottom::Wrong(why));
            }
        }
    }

    #[test]
    fn a_task_whose_conversation_is_gone_says_whether_the_user_rejected_it() {
        use TaskState::{Failed, NeedsReview, Passed, Verifying};
        for (state, previous, name) in [
            (Failed, NeedsReview, "rejected by you"),
            (Passed, Verifying, "failed"),
        ] {
            let overview = lost(state, previous);
            let mut app = app(Scheme::Plain, vec![overview.clone()]);
            render(&mut app, 120, 34);
            open(&mut app, results(&overview), &named);
            let shown = text(&render(&mut app, 120, 34));
            assert!(shown.contains(&format!("✗ {name}")), "{shown}");
        }
    }
}
