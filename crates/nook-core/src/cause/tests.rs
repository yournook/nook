//! Each way in which a task comes to a person, built from the events that Nook records. What GitHub
//! and other tasks say is set on the task, as the store does it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use nook_test_support::assert_golden;
use strum::VariantArray as _;

use super::place::Runs;
use super::{Accepted, Action, ActionKind, Cause, CauseKind, InTheWay, NeedsYou, Place, needs_you};
use crate::activity::Activity;
use crate::by_hand::samples::sample_by_hand;
use crate::check::event::samples::sample_result;
use crate::commit::event::samples::sample_diff;
use crate::config::OnFail;
use crate::dependency::{Blocker, BlockerStatus, Holder};
use crate::earlier::Earlier;
use crate::earlier::event::samples::sample_conflict as sample_update_conflict;
use crate::event::{
    CheckOutcome, CheckResult, CommitRecorded, Decider, Decision, Event, LeadActed, PushFailed,
    Retry, Signal, SignalKind, SignalsFound, StateChanged, Subject, Unused, Verdict,
};
use crate::issue::known::IssueRef;
use crate::lead::event::samples::sample_acted;
use crate::next_start::event::samples::sample_start_failed;
use crate::protocol::TaskNotClosed;
use crate::pull_request::closing::samples::queued_and_closed;
use crate::pull_request::event::samples::{sample_pull_request, sample_push_failed, sample_status};
use crate::pull_request::{
    JobEnd, JobEnded, Mergeability, PullRequestCheckOutcome, PullRequestState,
};
use crate::queue::Turn;
use crate::start::event::samples::sample_conflict as sample_start_conflict;
use crate::status::{IfResumed, StepLog, TaskDetails, outline};
use crate::store::fixture::{created, recorded};
use crate::task::event::samples::sample_limit;
use crate::task::history::History;
use crate::task::{BeforeResume, NotClosed, Task, TaskId, TaskState};
use crate::transition::{Trigger, transitions};

const GONE: &str = "the conversation is gone; /home/me/.x";

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

/// A task that is about to be shown.
struct Shown {
    task: Task,
    events: Vec<Event>,
    /// Whether its agent can go on in its conversation.
    resumes: bool,
    /// The tasks that it needs and that are not done.
    not_done: Vec<Holder>,
    in_the_way: InTheWay,
}

impl Shown {
    fn of(events: Vec<Event>) -> Self {
        let folded = recorded(events.clone()).iter().fold(None, Task::after);
        Self {
            task: folded.unwrap(),
            events,
            resumes: true,
            not_done: Vec::new(),
            in_the_way: InTheWay::default(),
        }
    }

    /// The same while `change` made something refuse its commands.
    fn refused(mut self, change: impl FnOnce(&mut InTheWay)) -> Self {
        change(&mut self.in_the_way);
        self
    }

    /// A task with a commit that goes from `from` to where `trigger` leads, after `before`.
    fn stopped(from: TaskState, trigger: Trigger, before: Vec<Event>) -> Self {
        let change = StateChanged::new(from, trigger, "what was recorded".to_owned()).unwrap();
        Self::ended(before, change)
    }

    fn ended(before: Vec<Event>, change: StateChanged) -> Self {
        let mut events = vec![Event::TaskCreated(created("nook/1"))];
        events.extend(commit());
        events.extend(before);
        events.push(Event::StateChanged(change));
        Self::of(events)
    }

    fn passed() -> Self {
        Self::stopped(TaskState::Verifying, Trigger::ChecksPassed, Vec::new())
    }

    /// One that waits, and never had a commit.
    fn waiting() -> Self {
        let mut shown = Self::of(vec![Event::TaskCreated(created("nook/1"))]);
        shown.task.state = TaskState::Waiting;
        shown.resumes = false;
        shown
    }

    /// A Passed one whose worktree was ready, with commits that a person made since.
    fn passed_with_commits_of_a_person() -> Self {
        let (from, trigger) = (TaskState::Preparing, Trigger::PreparationSucceeded);
        let ready = StateChanged::new(from, trigger, "ready".to_owned()).unwrap();
        let before = vec![Event::StateChanged(ready)];
        Self::stopped(TaskState::Verifying, Trigger::ChecksPassed, before)
            .with(|task| task.by_hand = Some(Box::new(sample_by_hand())))
    }

    fn with(mut self, change: impl FnOnce(&mut Task)) -> Self {
        change(&mut self.task);
        self
    }

    /// The same while task 2, which it needs, is in `state`.
    fn while_the_other_is(mut self, state: TaskState) -> Self {
        self.not_done = vec![Holder { task: id(2), state }];
        self
    }

    /// A Passed one with the pull request that `change` makes of the sample.
    fn on_github(change: impl FnOnce(&mut crate::pull_request::PullRequestStatus)) -> Self {
        let mut status = sample_status();
        change(&mut status);
        Self::passed().with(|task| {
            task.pull_request = Some(sample_pull_request());
            task.pull_request_status = Some(status);
        })
    }

    fn accepted(&self) -> Accepted {
        let history = History::read(recorded(self.events.clone()));
        let not_done = self.not_done.clone();
        Accepted::of(&self.task, &history, not_done, self.in_the_way.clone())
    }

    fn details(&self) -> TaskDetails {
        let history = History::read(recorded(self.events.clone()));
        let mut details = outline(self.task.clone(), Path::new("/none"), history);
        details.logs = vec![log("setup", 1), log("agent", 1), log("teardown", 1)];
        details.logs.extend([log("check-1", 1), log("check-2", 1)]);
        let does = IfResumed {
            agent: "fake".to_owned(),
            talks: false,
            prompt: None,
        };
        details.take_resume(self.resumes.then_some(does).ok_or(GONE.to_owned()));
        details
    }

    fn told(&self) -> Option<NeedsYou> {
        needs_you(&self.task, &self.accepted(), &self.details())
    }
}

fn log(step: &str, run: u32) -> StepLog {
    StepLog {
        step: step.to_owned(),
        run,
        name: format!("the {step}"),
        ended: true,
        stdout: format!("/l/{run}/{step}.stdout").into(),
        stderr: format!("/l/{run}/{step}.stderr").into(),
    }
}

/// The place of [`log`].
fn place_of(step: &str, run: u32) -> Place {
    Place::Log {
        name: format!("the {step}"),
        run: Some(run),
        files: ["stdout", "stderr"]
            .map(|end| PathBuf::from(format!("/l/{run}/{step}.{end}")))
            .to_vec(),
    }
}

fn commit() -> [Event; 2] {
    [
        Event::CommitRecorded(CommitRecorded {
            commit: "c0ffee".to_owned(),
            created: true,
        }),
        Event::DiffSummaryRecorded(sample_diff()),
    ]
}

fn result(name: &str, on_fail: OnFail, outcome: CheckOutcome) -> Event {
    Event::CheckResult(CheckResult {
        name: name.to_owned(),
        on_fail,
        outcome,
        taken_from: None,
        ..sample_result()
    })
}

fn signals<const N: usize>(kinds: [SignalKind; N]) -> Event {
    let signal = |kind| Signal {
        kind,
        subject: None,
        detail: "test".to_owned(),
    };
    Event::SignalsFound(SignalsFound {
        signals: kinds.map(signal).to_vec(),
    })
}

fn in_review<const N: usize>(kinds: [SignalKind; N]) -> Shown {
    let before = vec![signals(kinds)];
    Shown::stopped(TaskState::Verifying, Trigger::SignalsFound, before)
}

fn not_passed(outcomes: &[CheckOutcome]) -> Shown {
    let names = ["test", "e2e"].into_iter().zip(outcomes);
    let results = names.map(|(name, &outcome)| result(name, OnFail::Fail, outcome));
    let results = results.collect();
    Shown::stopped(TaskState::Verifying, Trigger::CheckFailed, results)
}

/// A gate ran out of time, and a person committed something since.
fn slow_with_commits_of_a_person(is_ready: bool) -> Shown {
    let (from, trigger) = (TaskState::Preparing, Trigger::PreparationSucceeded);
    let ready = StateChanged::new(from, trigger, "ready".to_owned()).unwrap();
    let ready = is_ready.then_some(Event::StateChanged(ready));
    let slow = result("test", OnFail::Fail, CheckOutcome::TimedOut);
    let before = ready.into_iter().chain([slow]).collect();
    Shown::stopped(TaskState::Verifying, Trigger::CheckFailed, before)
        .with(|task| task.by_hand = Some(Box::new(sample_by_hand())))
}

/// Protects `docs/lead.md#small-things`.
#[test]
fn what_a_lead_found_out_is_the_first_place_while_the_causes_are_the_same() {
    let failed = || not_passed(&[CheckOutcome::Failed]);
    let without = failed().told().unwrap();
    let left = |causes: Vec<String>| {
        let mut shown = failed();
        let acted = LeadActed {
            causes,
            ..sample_acted(None, 1)
        };
        shown.events.push(Event::LeadActed(Box::new(acted)));
        shown.told().unwrap()
    };
    let mut with = left(without.causes.iter().map(Cause::describe).collect());
    let place = with.causes[0].look_at.remove(0);
    let expected = Place::FromLead {
        label: "app".to_owned(),
        text: "the lint gate failed".to_owned(),
    };
    assert_eq!(place, expected);
    // It is only shown. What a person can do is as before.
    assert_eq!(with, without);
    assert_eq!(left(vec!["something else".to_owned()]), without);
}

fn given_up(task: u64) -> Holder {
    Holder {
        task: id(task),
        state: TaskState::Dropped,
    }
}

fn blocked_by(status: BlockerStatus) -> Vec<Blocker> {
    let issue = IssueRef {
        repository: None,
        number: 3,
    };
    vec![Blocker { issue, status }]
}

fn stuck_behind(task: &mut Task, holder: Holder) {
    let mut turn = Turn::new(std::time::UNIX_EPOCH);
    turn.stuck_behind = vec![holder];
    task.turn = Some(Box::new(turn));
}

fn changed_earlier() -> Vec<Earlier> {
    vec![Earlier {
        task: id(2),
        had: Some("c1".to_owned()),
        now: Some("c2".to_owned()),
        closed: None,
    }]
}

/// An earlier task that has what it had.
fn merged_earlier() -> Vec<Earlier> {
    vec![Earlier {
        now: Some("c1".to_owned()),
        closed: Some(TaskState::Merged),
        ..changed_earlier().remove(0)
    }]
}

/// Only checks with `outcomes` on GitHub, and nothing else that is wrong there.
fn ci(outcomes: &[PullRequestCheckOutcome]) -> Shown {
    Shown::on_github(|status| {
        status.mergeability = Mergeability::Clean;
        status.reviews.clear();
        let check = status.checks[1].clone();
        let checks = (1..).zip(outcomes).map(|(job, &outcome)| {
            let mut check = check.clone();
            check.name = format!("job {job}");
            check.job = Some(job);
            check.outcome = outcome;
            check
        });
        status.checks = checks.collect();
    })
}

/// Each way in which a task comes to a person, with the causes and the actions, in their order.
#[expect(clippy::too_many_lines, reason = "it is a table")]
fn ways() -> Vec<(Shown, &'static str, &'static str)> {
    use CheckOutcome::{Failed, TimedOut};
    use PullRequestCheckOutcome as Ci;
    use SignalKind::{
        EarlierTaskChanged, GateNotPassed, NoteLeft, NothingChanged, ProtectedFileChanged,
        ResultChanged,
    };
    use TaskState::{NeedsReview, Preparing, Running, Verifying};
    use Trigger::{
        AgentFailed, AgentTimedOut, CheckNotStarted, CommitFailed, DaemonCrashed, Interrupted,
        PreparationFailed, SettingsChanged,
    };

    let stopped = |from, trigger| Shown::stopped(from, trigger, Vec::new());
    let without_conversation = |mut shown: Shown| {
        shown.resumes = false;
        shown
    };
    let all = "resume, retry, recheck, drop";
    let review = "approve, reject, resume, recheck, drop";
    let read = "approve, resume, reject, drop";
    let rejected = Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict: Verdict::Rejected {
            reason: "no".to_owned(),
        },
    };
    let mut at_limit = StateChanged::new(Running, AgentFailed, "limit".to_owned()).unwrap();
    at_limit.usage_limit = Some(sample_limit());
    let slow = vec![
        result("mutants", OnFail::Review, TimedOut),
        signals([GateNotPassed]),
    ];
    let nothing_recorded = Shown::of(vec![
        Event::TaskCreated(created("nook/1")),
        Event::StateChanged(StateChanged::new(Running, AgentFailed, "x".to_owned()).unwrap()),
    ]);
    let not_pushed = |shown: Shown, in_update| {
        shown.with(|task| {
            task.push_failed = Some(PushFailed {
                in_update,
                ..sample_push_failed()
            });
        })
    };
    let earlier_changed = || Shown::passed().with(|task| task.earlier = changed_earlier());
    let merged = || Shown::on_github(|status| status.state = PullRequestState::Merged);
    let [_, refused] = queued_and_closed();
    vec![
        (
            not_passed(&[Failed]),
            "gate_failed",
            "fix, resume, retry, recheck, drop",
        ),
        (
            not_passed(&[TimedOut]),
            "gate_timed_out",
            "more_time, fix, resume, retry, recheck, drop",
        ),
        (
            not_passed(&[TimedOut, TimedOut]),
            "gate_timed_out",
            "more_time, fix, resume, retry, recheck, drop",
        ),
        (
            not_passed(&[TimedOut, Failed]),
            "gate_failed",
            "fix, more_time, resume, retry, recheck, drop",
        ),
        (
            without_conversation(not_passed(&[Failed])),
            "gate_failed",
            "fix, retry, recheck, drop",
        ),
        // Nook was to retry it, and could not.
        (
            not_passed(&[Failed]).with(|task| task.start_failed = Some(sample_start_failed())),
            "gate_failed, start_failed",
            "fix, resume, retry, recheck, drop",
        ),
        (
            Shown::ended(
                Vec::new(),
                StateChanged::decided(NeedsReview, rejected).unwrap(),
            ),
            "rejected",
            "resume, retry, drop",
        ),
        (
            not_passed(&[]).with(|task| {
                task.before_resume = Some(Box::new(BeforeResume {
                    state: NeedsReview,
                    reason: "secret".to_owned(),
                    previous_state: None,
                }));
            }),
            "conversation_gone",
            "retry, resume, recheck, drop",
        ),
        (Shown::ended(Vec::new(), at_limit), "limit_reached", all),
        (
            stopped(Preparing, PreparationFailed),
            "preparation_failed",
            "retry, resume, drop",
        ),
        (stopped(Running, AgentFailed), "agent_failed", all),
        (
            without_conversation(stopped(Running, AgentFailed)),
            "agent_failed",
            "retry, recheck, drop",
        ),
        // There is nothing that a gate could check.
        (nothing_recorded, "agent_failed", "resume, retry, drop"),
        (stopped(Running, AgentTimedOut), "agent_timed_out", all),
        (stopped(Running, Interrupted), "stopped_by_person", all),
        (stopped(Verifying, DaemonCrashed), "daemon_stopped", all),
        (stopped(Verifying, CommitFailed), "commit_failed", all),
        (
            stopped(Verifying, SettingsChanged),
            "git_settings_changed",
            "recheck, resume, retry, drop",
        ),
        (
            stopped(Verifying, CheckNotStarted),
            "gate_not_run",
            "recheck, resume, retry, drop",
        ),
        // It stopped before Nook recorded by what.
        (
            stopped(Running, AgentFailed).with(|task| task.stopped_by = None),
            "unknown",
            all,
        ),
        (
            in_review([ProtectedFileChanged, NoteLeft]),
            "review",
            review,
        ),
        (in_review([]), "review", review),
        (in_review([NoteLeft]), "note_left", read),
        (
            in_review([NothingChanged, NoteLeft]),
            "nothing_changed",
            read,
        ),
        (
            in_review([ResultChanged, NothingChanged]),
            "result_changed",
            review,
        ),
        (
            Shown::stopped(Verifying, Trigger::SignalsFound, slow),
            "review",
            "more_time, approve, reject, resume, recheck, drop",
        ),
        (
            in_review([EarlierTaskChanged]).with(|task| task.earlier = changed_earlier()),
            "review",
            "update, approve, reject, resume, recheck, drop",
        ),
        (
            in_review([EarlierTaskChanged]).with(|task| {
                task.earlier = changed_earlier();
                task.update_conflict = Some(Box::new(sample_update_conflict()));
            }),
            "review",
            "fix, approve, reject, resume, recheck, drop",
        ),
        // Git has other commits than Nook, so what was found says nothing about them.
        (
            in_review([NoteLeft]).with(|task| task.by_hand = Some(Box::new(sample_by_hand()))),
            "note_left",
            "resume, reject, drop",
        ),
        // A recheck takes them over if the worktree was ready, and then every gate runs.
        (
            slow_with_commits_of_a_person(true),
            "gate_timed_out",
            "fix, resume, retry, recheck, drop",
        ),
        (
            slow_with_commits_of_a_person(false),
            "gate_timed_out",
            "fix, resume, retry, drop",
        ),
        (
            Shown::waiting().with(|task| {
                task.after = vec![id(2)];
                task.held_back_by = vec![given_up(2)];
                stuck_behind(task, given_up(2));
            }),
            "stuck_behind",
            "change --not-after 2, behind 2, drop",
        ),
        (
            Shown::waiting().with(|task| {
                task.blocked_by = blocked_by(BlockerStatus::Task { task: id(2) });
                task.held_back_by = vec![given_up(2)];
                stuck_behind(task, given_up(2));
            }),
            "stuck_behind",
            "on_github, behind 2, drop",
        ),
        (
            Shown::waiting().with(|task| {
                task.after = vec![id(3)];
                task.held_back_by = vec![Holder {
                    task: id(3),
                    state: TaskState::Waiting,
                }];
                stuck_behind(task, given_up(2));
            }),
            "stuck_behind",
            "correct_other, behind 2, drop",
        ),
        (
            Shown::waiting().with(|task| {
                task.after = vec![id(5), id(6)];
                let mut turn = Turn::new(std::time::UNIX_EPOCH);
                turn.conflict = Some(Box::new(sample_start_conflict()));
                task.turn = Some(Box::new(turn));
            }),
            "start_conflict",
            "correct_other, change --not-after 5, change --not-after 6, drop",
        ),
        // It waits for task 5 only because of an issue on GitHub, which the command cannot end.
        (
            Shown::waiting().with(|task| {
                task.after = vec![id(6)];
                let mut turn = Turn::new(std::time::UNIX_EPOCH);
                turn.conflict = Some(Box::new(sample_start_conflict()));
                task.turn = Some(Box::new(turn));
            }),
            "start_conflict",
            "correct_other, change --not-after 6, drop",
        ),
        (
            Shown::waiting().with(|task| {
                task.blocked_by = blocked_by(BlockerStatus::NotPlanned);
            }),
            "not_planned",
            "on_github, drop",
        ),
        (
            Shown::of(vec![Event::TaskCreated(created("nook/1"))]).with(|task| {
                task.state = Running;
                task.interactive = true;
                task.activity = Some(Activity {
                    last_output: None,
                    last_operation: None,
                    waits_for_user: true,
                });
            }),
            "answer",
            "attach",
        ),
        // What the earlier task has now is in its merge already.
        (
            in_review([EarlierTaskChanged]).with(|task| task.earlier = merged_earlier()),
            "review",
            "update, approve, reject, resume, recheck, drop",
        ),
        // The earlier task changed after this one had stopped, so no signal says it.
        (
            not_passed(&[CheckOutcome::Failed]).with(|task| task.earlier = changed_earlier()),
            "gate_failed",
            "fix, resume, retry, recheck, update, drop",
        ),
        (
            in_review([ProtectedFileChanged]).with(|task| task.earlier = changed_earlier()),
            "review",
            "approve, reject, resume, recheck, update, drop",
        ),
        (
            in_review([ProtectedFileChanged])
                .with(|task| task.earlier = changed_earlier())
                .while_the_other_is(Running),
            "review",
            "approve, reject, resume, recheck, drop",
        ),
        // It was merged as this one has it, so an update could find nothing new.
        (
            in_review([ProtectedFileChanged]).with(|task| task.earlier = merged_earlier()),
            "review",
            "approve, reject, resume, recheck, drop",
        ),
        (earlier_changed(), "earlier_changed", "update, resume, drop"),
        // An update waits until the earlier one is done, and a dropped one never is.
        (
            earlier_changed().while_the_other_is(Running),
            "earlier_changed",
            "correct_other, resume, drop",
        ),
        (
            earlier_changed().while_the_other_is(TaskState::Dropped),
            "earlier_changed",
            "resume, drop",
        ),
        (
            Shown::passed_with_commits_of_a_person().with(|task| task.earlier = changed_earlier()),
            "earlier_changed",
            "recheck, resume, drop",
        ),
        (
            Shown::passed().with(|task| {
                task.update_conflict = Some(Box::new(sample_update_conflict()));
            }),
            "update_conflict",
            "fix, resume, drop",
        ),
        // Its pull request is open, and an earlier task was merged.
        (
            not_pushed(ci(&[]), true).with(|task| task.earlier = merged_earlier()),
            "update_failed",
            "update, resume, drop",
        ),
        // Nobody can update what has nothing of another task.
        (
            not_pushed(Shown::passed(), true),
            "update_failed",
            "resume, drop",
        ),
        (
            not_pushed(Shown::passed(), false),
            "push_failed",
            "open_pull_request, drop",
        ),
        (
            not_pushed(Shown::passed_with_commits_of_a_person(), false),
            "push_failed",
            "recheck, drop",
        ),
        (
            Shown::on_github(|status| status.state = PullRequestState::Closed),
            "pull_request_closed",
            "fix, open_pull_request, drop",
        ),
        // A new one would show the changes of the earlier task too.
        (
            Shown::on_github(|status| status.state = PullRequestState::Closed).with(|task| {
                task.earlier = merged_earlier();
                task.earlier[0].closed = None;
            }),
            "pull_request_closed",
            "fix, drop",
        ),
        // It waits in the queue for a retry that never comes.
        (
            Shown {
                task: refused,
                resumes: false,
                ..Shown::of(vec![Event::TaskCreated(created("nook/1"))])
            },
            "pull_request_closed",
            "on_github, drop",
        ),
        (merged(), "pull_request_merged", "clean, drop"),
        // It went on after the merge.
        (
            merged().with(|task| task.commit = Some("c2".to_owned())),
            "pull_request_merged",
            "open_pull_request, clean, drop",
        ),
        (
            merged().with(|task| task.not_closed = Some(NotClosed::Fails("busy".to_owned()))),
            "not_closed",
            "clean",
        ),
        // A person pushed that commit, and nothing records that the pull request has it.
        (
            merged().with(|task| {
                task.commit = Some("c2".to_owned());
                task.not_closed = Some(NotClosed::Fails("busy".to_owned()));
            }),
            "not_closed",
            "clean",
        ),
        // Nothing is in the way of a drop.
        (
            merged().with(|task| task.not_closed = Some(NotClosed::ByMerge("no login".to_owned()))),
            "not_closed",
            "clean, drop",
        ),
        // The merge comes before what stopped the task.
        (
            merged().with(|task| {
                task.state = TaskState::Error;
                task.not_closed = Some(NotClosed::Fails("busy".to_owned()));
            }),
            "not_closed, unknown",
            "clean, resume, retry, recheck",
        ),
        // What is in the way now takes the place of the command that it refuses.
        (
            stopped(Running, AgentFailed).refused(|it| it.settings = Some("a typo".to_owned())),
            "agent_failed",
            "correct_settings",
        ),
        (
            in_review([ProtectedFileChanged]).refused(|it| it.settings = Some("a typo".to_owned())),
            "review",
            "approve, reject, correct_settings",
        ),
        (
            stopped(Running, AgentFailed).refused(|it| it.retry = Some("no agent".to_owned())),
            "agent_failed",
            "resume, correct_settings, recheck, drop",
        ),
        // Both say the same, and it is named once.
        (
            not_passed(&[Failed]).refused(|it| {
                it.fix = Some("no agent".to_owned());
                it.retry.clone_from(&it.fix);
            }),
            "gate_failed",
            "correct_settings, resume, recheck, drop",
        ),
        (
            stopped(Running, AgentFailed).refused(|it| it.room = Some("no slot".to_owned())),
            "agent_failed",
            "resume, retry, wait, drop",
        ),
        (
            Shown::on_github(|_| {}),
            "pull_request_conflict, changes_requested, ci_failed",
            "fix, resume, rerun_ci, drop",
        ),
        (
            Shown::on_github(|status| status.checks.clear()),
            "pull_request_conflict, changes_requested",
            "fix, resume, drop",
        ),
        (
            Shown::on_github(|status| {
                status.checks.clear();
                status.reviews.clear();
            }),
            "pull_request_conflict",
            "fix, resume, drop",
        ),
        (
            Shown::on_github(|status| {
                status.checks.clear();
                status.mergeability = Mergeability::Clean;
            }),
            "changes_requested",
            "fix, resume, drop",
        ),
        (
            ci(&[Ci::Failed]),
            "ci_failed",
            "fix, rerun_ci, resume, drop",
        ),
        (
            ci(&[Ci::CutOff]),
            "ci_cut_off",
            "rerun_ci, fix, resume, drop",
        ),
        (
            ci(&[Ci::CutOff, Ci::Failed]),
            "ci_cut_off, ci_failed",
            "rerun_ci, fix, resume, drop",
        ),
        // After the second time, the code can be the reason.
        (
            ci(&[Ci::CutOff]).with(|task| {
                let status = task.pull_request_status.as_mut().unwrap();
                status.checks[0].job_end = Some(JobEnd {
                    run: 1,
                    how: JobEnded::CutOff,
                    step: None,
                    seconds: Some(90),
                    cut_off_before: vec![Some(60)],
                });
            }),
            "ci_cut_off",
            "fix, rerun_ci, resume, drop",
        ),
        // One was cut off more often than the other, which are two causes of the same kind.
        (
            ci(&[Ci::CutOff, Ci::CutOff]).with(|task| {
                let status = task.pull_request_status.as_mut().unwrap();
                status.checks[1].job_end = Some(JobEnd {
                    run: 1,
                    how: JobEnded::CutOff,
                    step: None,
                    seconds: Some(90),
                    cut_off_before: vec![Some(60)],
                });
            }),
            "ci_cut_off, ci_cut_off",
            "fix, rerun_ci, resume, drop",
        ),
    ]
}

/// The kinds of `causes` as a program gets them.
fn kinds(causes: &[Cause]) -> String {
    let names = causes.iter().map(|cause| name(&cause.kind));
    names.collect::<Vec<_>>().join(", ")
}

fn name(kind: &impl serde::Serialize) -> String {
    let name = serde_json::to_value(kind).unwrap();
    name.as_str().unwrap().to_owned()
}

/// The kinds of the actions, with the other tasks that a command names.
fn actions(told: &NeedsYou) -> String {
    let names = told.actions.iter().map(|action| {
        let command = action.command.as_deref().unwrap_or_default();
        let others = match action.kind {
            ActionKind::Change => command.strip_prefix("nook task change 1"),
            ActionKind::Behind => command.strip_prefix("nook task behind"),
            _ => Some(""),
        };
        name(&action.kind) + others.unwrap()
    });
    names.collect::<Vec<_>>().join(", ")
}

#[test]
fn each_way_to_a_person_has_its_cause_and_what_helps_best_first() {
    for (number, (shown, causes, helps)) in (1..).zip(ways()) {
        let told = shown
            .told()
            .unwrap_or_else(|| panic!("way {number}: nothing"));
        let found = (kinds(&told.causes), actions(&told));
        assert_eq!(found, (causes.to_owned(), helps.to_owned()), "way {number}");
    }
}

/// Drawn as they are by a test of the terminal UI, `every_way_to_a_person_is_drawn_as_the_core_says`,
/// so that it cannot forget a cause or an action. Each field is on a line of its own, so that Git
/// can merge two new ones.
#[test]
fn the_terminal_ui_gets_each_way_to_a_person() {
    let ways = ways().into_iter().map(|(shown, ..)| {
        let mut details = shown.details();
        details.runs = shown.task.runs;
        details.task.needs_you = shown.told().map(Box::new);
        // A message of its own says that a merged task is not closed.
        let not_closed = shown.task.not_closed.as_ref();
        let not_closed = not_closed.map(|not_closed| TaskNotClosed {
            task: shown.task.id,
            state_event: shown.task.state_event,
            why: not_closed.why().map(str::to_owned),
            by_merge: matches!(not_closed, NotClosed::ByMerge(_)),
        });
        let way = serde_json::json!({
            "task": shown.task,
            "details": details,
            "not_closed": not_closed,
        });
        serde_json::to_string_pretty(&way).unwrap() + "\n"
    });
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/ways.jsonl");
    assert_golden(golden, &ways.collect::<String>());
}

#[test]
fn the_first_action_goes_on_and_the_decisions_right_after_it() {
    let review = in_review([SignalKind::ProtectedFileChanged]);
    let slow = vec![
        result("mutants", OnFail::Review, CheckOutcome::TimedOut),
        signals([SignalKind::GateNotPassed]),
    ];
    let slow = Shown::stopped(TaskState::Verifying, Trigger::SignalsFound, slow);
    let refused = in_review([SignalKind::ProtectedFileChanged])
        .refused(|it| it.settings = Some("a typo".to_owned()));
    for (shown, expected) in [
        (not_passed(&[CheckOutcome::Failed]), "fix"),
        (review, "approve, reject"),
        (slow, "more_time, approve, reject"),
        // The conversation comes before the rejection here.
        (in_review([SignalKind::NoteLeft]), "approve"),
        (refused, "approve, reject"),
    ] {
        let mut told = shown.told().unwrap();
        let all = told.actions.len();
        told.actions.retain(|action| action.goes_on);
        assert_eq!(actions(&told), expected);
        assert!(told.actions.len() < all, "{expected}");
    }
}

#[test]
fn the_ways_have_every_cause_and_every_action() {
    let told: Vec<_> = ways()
        .iter()
        .filter_map(|(shown, ..)| shown.told())
        .collect();
    for kind in CauseKind::VARIANTS {
        let mut causes = told.iter().flat_map(|told| &told.causes);
        assert!(causes.any(|cause| cause.kind == *kind), "{kind:?}");
    }
    for kind in ActionKind::VARIANTS {
        let mut actions = told.iter().flat_map(|told| &told.actions);
        assert!(actions.any(|action| action.kind == *kind), "{kind:?}");
    }
}

/// What the state table has to allow for `kind`. `None` if it changes no state.
fn trigger_of(kind: ActionKind) -> Option<Trigger> {
    match kind {
        ActionKind::Approve => Some(Trigger::Approve),
        ActionKind::Reject => Some(Trigger::Reject),
        ActionKind::Fix => Some(Trigger::Fix),
        ActionKind::Resume => Some(Trigger::Resume),
        ActionKind::Retry => Some(Trigger::Retry),
        ActionKind::Recheck | ActionKind::MoreTime => Some(Trigger::Recheck),
        ActionKind::Update => Some(Trigger::Update),
        ActionKind::Clean => Some(Trigger::Clean),
        ActionKind::Drop => Some(Trigger::Drop),
        ActionKind::Attach
        | ActionKind::RerunCi
        | ActionKind::OpenPullRequest
        | ActionKind::Change
        | ActionKind::Behind
        | ActionKind::CorrectOther
        | ActionKind::CorrectSettings
        | ActionKind::Wait
        | ActionKind::OnGitHub => None,
    }
}

/// Fails unless a person learns why, and gets only what the state allows, each once.
#[track_caller]
fn assert_helps(task: &Task, told: &NeedsYou) {
    let state = task.state;
    assert!(
        !told.causes.is_empty() && !told.actions.is_empty(),
        "{state}"
    );
    for action in &told.actions {
        let trigger = trigger_of(action.kind);
        let mut rows = transitions();
        let is_allowed =
            trigger.is_none_or(|of| rows.any(|(from, by, _)| (from, by) == (Some(state), of)));
        assert!(is_allowed, "{state}: {action:?}");
        assert!(!action.does.is_empty(), "{action:?}");
        let outside = matches!(
            action.kind,
            ActionKind::CorrectOther
                | ActionKind::CorrectSettings
                | ActionKind::Wait
                | ActionKind::OnGitHub
        );
        assert_eq!(action.command.is_none(), outside, "{action:?}");
        let alike = told.actions.iter().filter(|it| *it == action);
        assert_eq!(alike.count(), 1, "{action:?}");
    }
}

#[test]
fn every_state_that_needs_a_person_has_a_cause_and_only_what_it_allows() {
    let mut needed = 0;
    for (from, trigger, to) in transitions() {
        let Some(from) = from else { continue };
        for resumes in [true, false] {
            let shown = Shown {
                resumes,
                ..Shown::stopped(from, trigger, Vec::new())
            };
            assert_eq!(shown.task.state, to);
            let told = shown.told();
            let way = format!("{from} {trigger} {to}");
            assert_eq!(told.is_some(), shown.task.needs_person(), "{way}");
            if let Some(told) = told {
                assert_helps(&shown.task, &told);
                needed += 1;
            }
        }
    }
    assert!(needed > 20, "{needed}");
    for (shown, ..) in ways() {
        assert_helps(&shown.task, &shown.told().unwrap());
    }
}

/// Whatever else helps for the same cause.
#[test]
fn what_would_change_nothing_is_not_named() {
    let kinds = |shown: &Shown| {
        let actions = shown.told().unwrap().actions.into_iter();
        actions.map(|it| it.kind).collect::<Vec<_>>()
    };
    // No gate ran, so an agent would hear of nothing to fix.
    let gone = Shown::stopped(TaskState::Preparing, Trigger::ConversationGone, Vec::new());
    assert!(gone.task.can_be_fixed());
    assert!(!kinds(&gone).contains(&ActionKind::Fix));
    // It has the changes by now, so nothing has to wait for the other task.
    let updated =
        in_review([SignalKind::EarlierTaskChanged]).while_the_other_is(TaskState::Running);
    let kinds = kinds(&updated);
    assert!(!kinds.contains(&ActionKind::CorrectOther), "{kinds:?}");
}

/// A task that needs nobody has neither, whatever is known about it.
#[test]
fn a_task_that_goes_on_has_no_cause() {
    for &state in TaskState::VARIANTS {
        let shown = Shown::passed().with(|task| {
            task.state = state;
            task.start_failed = Some(sample_start_failed());
        });
        let needs = matches!(
            state,
            TaskState::NeedsReview | TaskState::Failed | TaskState::Error
        );
        assert_eq!(shown.told().is_some(), needs, "{state}");
    }
    let first_try = Shown::on_github(|status| status.state = PullRequestState::Merged)
        .with(|task| task.not_closed = Some(NotClosed::MayPass));
    assert_eq!(first_try.told(), None);
    // The push is tried again after the next run, which begins anew.
    let queued = Shown::passed().with(|task| {
        task.state = TaskState::Queued;
        task.push_failed = Some(sample_push_failed());
    });
    assert_eq!(queued.told(), None);
}

/// The first cause of `shown`.
fn first(shown: &Shown) -> Cause {
    shown.told().unwrap().causes.remove(0)
}

#[test]
fn a_cause_says_what_was_recorded_as_it_is() {
    let detail = |shown: &Shown| first(shown).detail;
    let why = "the setup failed\u{1b}[31m; run `git merge --abort`";
    let change = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationFailed,
        why.to_owned(),
    );
    let shown = Shown::ended(Vec::new(), change.unwrap());
    assert_eq!(detail(&shown).as_deref(), Some(why));
    let mut cause = first(&shown);
    assert_eq!(cause.text, "the worktree could not be prepared");
    assert_eq!(cause.describe(), format!("{}: {why}", cause.text));
    for nothing in [None, Some(String::new())] {
        cause.detail = nothing;
        assert_eq!(cause.describe(), "the worktree could not be prepared");
    }

    let on_github = Shown::on_github(|_| {}).told().unwrap();
    let details: Vec<_> = { on_github.causes.iter() }
        .map(|cause| cause.detail.as_deref())
        .collect();
    assert_eq!(details, [Some("main"), Some("by mika"), Some("test, docs")]);
    let cut_off = detail(&ci(&[PullRequestCheckOutcome::CutOff]));
    assert_eq!(cut_off.as_deref(), Some("cut off, no result: job 1"));

    let stuck = Shown::waiting().with(|task| {
        task.held_back_by = vec![given_up(2)];
        stuck_behind(task, given_up(2));
    });
    let first = first(&stuck);
    assert_eq!(first.kind, CauseKind::StuckBehind);
    assert_eq!(first.detail.as_deref(), Some("waits for task 2 (dropped)"));

    let conflict = Shown::passed().with(|task| {
        task.update_conflict = Some(Box::new(sample_update_conflict()));
    });
    let expected = "with task 1 in src/lib.rs";
    assert_eq!(detail(&conflict).as_deref(), Some(expected));
    let not_closed = Shown::on_github(|status| status.state = PullRequestState::Merged)
        .with(|task| task.not_closed = Some(NotClosed::Fails("it is busy".to_owned())));
    assert_eq!(detail(&not_closed).as_deref(), Some("it is busy"));
    for in_update in [true, false] {
        let failed = PushFailed {
            in_update,
            ..sample_push_failed()
        };
        let shown = Shown::passed().with(|task| task.push_failed = Some(failed));
        let expected = "the repository has no remote";
        assert_eq!(detail(&shown).as_deref(), Some(expected));
    }
}

#[test]
fn only_a_limit_is_over_at_a_time_that_is_known() {
    let mut change =
        StateChanged::new(TaskState::Running, Trigger::AgentFailed, "x".to_owned()).unwrap();
    change.usage_limit = Some(sample_limit());
    let at_limit = first(&Shown::ended(Vec::new(), change));
    assert_eq!(at_limit.over_at, sample_limit().ends_at);
    assert!(at_limit.over_at.is_some());
    let failed = Shown::stopped(TaskState::Running, Trigger::AgentFailed, Vec::new());
    assert_eq!(first(&failed).over_at, None);
}

#[test]
fn what_a_command_does_fits_the_cause() {
    let does = |shown: &Shown, kind| {
        let told = shown.told().unwrap();
        let action = told.actions.into_iter().find(|it| it.kind == kind);
        action.unwrap().does
    };
    let stopped = |from, trigger| Shown::stopped(from, trigger, Vec::new());
    let mut failed = not_passed(&[CheckOutcome::Failed]);
    let anew = "starts the agent in a new conversation";
    assert_eq!(does(&failed, ActionKind::Retry), anew);
    let goes_on = "lets the agent go on in its conversation";
    assert_eq!(does(&failed, ActionKind::Resume), goes_on);
    failed.resumes = false;
    let because = format!("{anew}, because it cannot go on: {GONE}");
    assert_eq!(does(&failed, ActionKind::Retry), because);

    let unprepared = stopped(TaskState::Preparing, Trigger::PreparationFailed);
    let first = "once what failed is corrected outside of Nook, ";
    let retry = does(&unprepared, ActionKind::Retry);
    assert_eq!(retry, format!("{first}{anew}"));
    let resume = does(&unprepared, ActionKind::Resume);
    assert_eq!(resume, format!("{first}{goes_on}"));

    let mut change =
        StateChanged::new(TaskState::Running, Trigger::AgentFailed, "x".to_owned()).unwrap();
    change.usage_limit = Some(sample_limit());
    let at_limit = Shown::ended(Vec::new(), change);
    let first = "once the limit is over, ";
    let retry = does(&at_limit, ActionKind::Retry);
    assert_eq!(retry, format!("{first}{anew}"));
    let resume = does(&at_limit, ActionKind::Resume);
    assert_eq!(resume, format!("{first}{goes_on}"));

    let note = in_review([SignalKind::NoteLeft]);
    assert_eq!(
        does(&note, ActionKind::Approve),
        "says that you have read it"
    );
    let nothing = in_review([SignalKind::NothingChanged]);
    assert_eq!(
        does(&nothing, ActionKind::Approve),
        "accepts that nothing was to change"
    );
    let review = in_review([]);
    let accepts = "accepts the changes as they are";
    assert_eq!(does(&review, ActionKind::Approve), accepts);

    let merged = |not_closed| {
        Shown::on_github(|status| status.state = PullRequestState::Merged).with(|task| {
            task.commit = Some("c2".to_owned());
            task.not_closed = not_closed;
        })
    };
    let closes = does(&merged(None), ActionKind::Clean);
    assert_eq!(closes, "closes the task and removes its worktree");
    let fails = merged(Some(NotClosed::Fails("busy".to_owned())));
    let at_once = "tries at once to close the task";
    assert_eq!(does(&fails, ActionKind::Clean), at_once);
    let opens = "opens a new pull request";
    assert_eq!(does(&merged(None), ActionKind::OpenPullRequest), opens);
    let not_pushed = |shown: Shown| {
        shown.with(|task| {
            task.push_failed = Some(PushFailed {
                in_update: false,
                ..sample_push_failed()
            });
        })
    };
    let again = does(&not_pushed(Shown::passed()), ActionKind::OpenPullRequest);
    assert_eq!(again, "tries the push again");
    let by_hand = not_pushed(Shown::passed_with_commits_of_a_person());
    let checks = "runs the gates on the commits that a person made";
    assert_eq!(does(&by_hand, ActionKind::Recheck), checks);
}

/// The sentence for a fix speaks of logs only where there are some.
#[test]
fn what_a_fix_gives_the_agent_fits_the_cause() {
    let wrong = "gives the agent what is wrong";
    let logs = "gives the agent what is wrong, with the end of the logs";
    let merges = "lets the agent merge the new changes";
    for (causes, expected) in [
        ("gate_failed", logs),
        ("gate_failed, start_failed", logs),
        ("gate_timed_out", logs),
        ("ci_failed", logs),
        ("ci_cut_off", logs),
        ("changes_requested", "gives the review to the agent"),
        (
            "pull_request_conflict",
            "lets the agent merge the base branch",
        ),
        ("pull_request_closed", "lets the agent do it another way"),
        ("update_conflict", merges),
        ("review", merges),
        // The agent gets all of them at once.
        ("pull_request_conflict, changes_requested", wrong),
        ("pull_request_conflict, changes_requested, ci_failed", logs),
    ] {
        let such = ways().into_iter().filter(|(_, known, _)| *known == causes);
        let told = such.map(|(shown, ..)| shown.told().unwrap());
        let mut fixes = told.flat_map(|told| told.actions);
        let fix = fixes.find(|it| it.kind == ActionKind::Fix);
        let fix = fix.unwrap_or_else(|| panic!("no way with a fix for {causes}"));
        assert_eq!(fix.does, expected, "{causes}");
    }
}

/// Each command that Nook refuses now is replaced, and the others stay.
#[test]
fn what_refuses_a_command_now_is_said_instead_of_it() {
    use ActionKind::{
        Approve, Attach, Clean, CorrectSettings, Drop, Fix, MoreTime, OpenPullRequest, Recheck,
        Reject, RerunCi, Resume, Retry, Update, Wait,
    };
    let kinds = [
        Attach,
        Approve,
        Reject,
        Fix,
        Resume,
        Retry,
        Recheck,
        MoreTime,
        Update,
        RerunCi,
        OpenPullRequest,
        Clean,
        Drop,
    ];
    let why = || Some("a reason".to_owned());
    let replaced = |in_the_way: &InTheWay, by: ActionKind| {
        let of = |&kind: &ActionKind| {
            let action = Action {
                kind,
                command: Some("nook task it 1".to_owned()),
                does: "does it".to_owned(),
                goes_on: false,
            };
            let instead = in_the_way.instead_of(action.clone());
            if instead == action {
                return None;
            }
            assert_eq!((instead.kind, instead.command), (by, None));
            Some((kind, instead.does))
        };
        let replaced: (Vec<_>, Vec<_>) = kinds.iter().filter_map(of).unzip();
        replaced
    };

    let settings = InTheWay {
        settings: why(),
        // It cannot be known then.
        fix: Some("another".to_owned()),
        retry: Some("another".to_owned()),
        room: why(),
    };
    let (found, does) = replaced(&settings, CorrectSettings);
    let read_them = [
        Fix,
        Resume,
        Retry,
        Recheck,
        MoreTime,
        Update,
        OpenPullRequest,
        Clean,
        Drop,
    ];
    assert_eq!(found, read_them);
    let says = "correct the settings of Nook: a reason";
    assert!(does.iter().all(|does| does == says), "{does:?}");

    let of_fix = InTheWay {
        fix: why(),
        ..InTheWay::default()
    };
    assert_eq!(replaced(&of_fix, CorrectSettings).0, [Fix]);
    let of_retry = InTheWay {
        retry: why(),
        ..InTheWay::default()
    };
    assert_eq!(replaced(&of_retry, CorrectSettings).0, [Retry]);

    let room = InTheWay {
        room: why(),
        ..InTheWay::default()
    };
    let (found, does) = replaced(&room, Wait);
    assert_eq!(found, [Recheck, MoreTime, Update]);
    let says = "wait with `nook task it 1`, which does it: a reason";
    assert_eq!(does[0], says);
    assert_eq!(replaced(&InTheWay::default(), Wait).0, []);
}

#[test]
fn a_command_names_the_task_and_no_other_one() {
    let told: Vec<_> = ways()
        .iter()
        .filter_map(|(shown, ..)| shown.told())
        .collect();
    let mut commands: Vec<_> = { told.iter().flat_map(|told| &told.actions) }
        .filter_map(|action| action.command.as_deref())
        .collect();
    commands.sort_unstable();
    commands.dedup();
    assert_eq!(
        commands,
        [
            "nook task approve 1",
            "nook task attach 1",
            "nook task behind 2",
            "nook task change 1 --not-after 2",
            "nook task change 1 --not-after 5",
            "nook task change 1 --not-after 6",
            "nook task clean 1",
            "nook task drop 1",
            "nook task fix 1",
            "nook task pr 1",
            "nook task recheck 1",
            "nook task recheck 1 --more-time",
            "nook task reject 1 --reason TEXT",
            "nook task rerun-ci 1",
            "nook task resume 1",
            "nook task retry 1",
            "nook task update 1",
        ]
    );
}

#[test]
fn what_is_left_to_do_elsewhere_names_what_it_is_about() {
    let outside: Vec<_> = { ways().into_iter() }
        .filter_map(|(shown, ..)| shown.told())
        .flat_map(|told| told.actions)
        .filter(|action| action.command.is_none())
        .map(|action| action.does)
        .collect();
    assert_eq!(
        outside,
        [
            "remove #3 from what blocks the issue on GitHub",
            "free task 3, which this one waits for",
            "correct task 6, and this one starts by itself",
            "correct task 6, and this one starts by itself",
            "remove #3 from what blocks the issue on GitHub",
            "let task 2 pass, so that this one can get its changes",
            "reopen the pull request on GitHub",
            "correct the settings of Nook: a typo",
            "correct the settings of Nook: a typo",
            "correct the settings of Nook: no agent",
            "correct the settings of Nook: no agent",
            "wait with `nook task recheck 1`, which runs the gates again, without the agent: \
             no slot",
        ]
    );
}

/// Every cause is from the run `run`, in which nobody talked to the agent.
fn runs(run: u32) -> Runs {
    Runs {
        stopped: run,
        judged: run,
        talks: Vec::new(),
    }
}

#[test]
fn a_cause_leads_to_where_it_can_be_seen() {
    use CheckOutcome::{Failed, Passed};

    let places = |shown: &Shown| first(shown).look_at;
    // `test` is the first check and `e2e` the second one.
    assert_eq!(places(&not_passed(&[Failed])), [place_of("check-1", 1)]);
    let second = not_passed(&[Passed, Failed]);
    assert_eq!(places(&second), [place_of("check-2", 1)]);
    // The last log is of a check here, and a teardown is not where it stopped.
    let mut details =
        Shown::stopped(TaskState::Running, Trigger::AgentFailed, Vec::new()).details();
    let kind = CauseKind::AgentFailed;
    let look_at = |details: &TaskDetails, stopped| super::place::of(kind, details, &runs(stopped));
    assert_eq!(look_at(&details, 1), [place_of("check-2", 1)]);
    details.logs.truncate(3);
    assert_eq!(look_at(&details, 1), [place_of("agent", 1)]);
    let worktree = Place::Worktree {
        path: details.worktree.clone(),
    };
    let not_committed = super::place::of(CauseKind::CommitFailed, &details, &runs(1));
    assert_eq!(not_committed, [place_of("agent", 1), worktree.clone()]);
    // Another run did not stop it.
    assert_eq!(look_at(&details, 2), []);
    details.logs.push(log("agent", 2));
    assert_eq!(look_at(&details, 2), [place_of("agent", 2)]);
    assert_eq!(look_at(&details, 1), [place_of("agent", 1)]);

    let page = Place::Page {
        url: sample_pull_request().url,
    };
    let ci_log = Place::Log {
        name: "test".to_owned(),
        run: None,
        files: vec!["/n/projects/app/logs/7/pull-request/2.log".into()],
    };
    let told = Shown::on_github(|_| {}).told().unwrap();
    // The other check has no log yet, so its page is there.
    let docs = Place::Page {
        url: "https://github.com/yournook/app/actions/runs/1/job/2".to_owned(),
    };
    let expected = [
        vec![page.clone()],
        vec![page.clone()],
        vec![ci_log, docs, page.clone()],
    ];
    let found: Vec<_> = told.causes.into_iter().map(|cause| cause.look_at).collect();
    assert_eq!(found, expected);
    let cut_off = ci(&[
        PullRequestCheckOutcome::CutOff,
        PullRequestCheckOutcome::Failed,
    ]);
    let [of_cut_off, of_failed] = [0, 1].map(|at| {
        let look_at = cut_off.told().unwrap().causes[at].look_at.clone();
        let Place::Log { name, .. } = look_at[0].clone() else {
            panic!("{look_at:?}")
        };
        (name, look_at.len())
    });
    assert_eq!(of_cut_off, ("job 1".to_owned(), 2));
    assert_eq!(of_failed, ("job 2".to_owned(), 2));

    let not_closed = Shown::on_github(|status| status.state = PullRequestState::Merged)
        .with(|task| task.not_closed = Some(NotClosed::Fails("busy".to_owned())));
    assert_eq!(places(&not_closed), [worktree, page]);
}

#[test]
fn a_signal_leads_to_what_it_is_about_once() {
    let found = |kind, subjects: Vec<Option<Subject>>| {
        let signals = subjects.into_iter().map(|subject| Signal {
            kind,
            subject,
            detail: "test".to_owned(),
        });
        let found = Event::SignalsFound(SignalsFound {
            signals: signals.collect(),
        });
        let shown = Shown::stopped(TaskState::Verifying, Trigger::SignalsFound, vec![found]);
        first(&shown).look_at
    };
    let file = |line| Subject::File {
        path: "src/lib.rs".to_owned(),
        line,
    };
    let changed = SignalKind::ProtectedFileChanged;
    let of_file = |line| Place::File {
        path: "src/lib.rs".to_owned(),
        line,
    };
    let files = vec![Some(file(Some(12))), Some(file(None)), Some(file(Some(12)))];
    let expected = [of_file(Some(12)), of_file(None)];
    assert_eq!(found(changed, files), expected);
    let note = found(SignalKind::NoteLeft, vec![Some(Subject::Note { run: 2 })]);
    assert_eq!(note, [Place::Message { run: 2 }]);
    assert_eq!(found(SignalKind::HighRisk, vec![None]), [Place::Diff]);
    // What the agent said last says why.
    let said = found(SignalKind::NothingChanged, vec![None]);
    assert_eq!(said, [Place::Message { run: 1 }]);
    let mut details = in_review([SignalKind::NothingChanged]).details();
    let nothing = CauseKind::NothingChanged;
    let look_at = |details: &TaskDetails| super::place::of(nothing, details, &runs(1));
    details.logs[1].ended = false;
    assert_eq!(look_at(&details), [place_of("agent", 1)]);
    details.logs.clear();
    assert_eq!(look_at(&details), []);
    // The detail of the signal names the task, the files, or the run of one that an older Nook
    // recorded.
    for named in [
        SignalKind::EarlierTaskChanged,
        SignalKind::BaseConflict,
        SignalKind::AgentUnheard,
    ] {
        assert_eq!(found(named, vec![None]), []);
    }
    let unknown = Subject::Check {
        name: "unknown".to_owned(),
    };
    assert_eq!(found(SignalKind::GateNotPassed, vec![Some(unknown)]), []);
}

/// The logs of a gate that had `outcomes`, one in each run, if a signal of `kind` names it. The
/// second run is on another commit, and the last one has another gate after it.
fn logs_of_runs(kind: SignalKind) -> Vec<Place> {
    let outcomes = [
        (CheckOutcome::Passed, "c0ffee"),
        (CheckOutcome::Passed, "0ther"),
        (CheckOutcome::Failed, "c0ffee"),
        (CheckOutcome::Failed, "c0ffee"),
    ];
    let subject = Some(Subject::Check {
        name: "test".to_owned(),
    });
    let signal = Signal {
        kind,
        subject,
        detail: "test".to_owned(),
    };
    let found = Event::SignalsFound(SignalsFound {
        signals: vec![signal],
    });
    let shown = Shown::stopped(TaskState::Verifying, Trigger::SignalsFound, vec![found]);
    let mut details = shown.details();
    details.runs = 4;
    details.checks = { (1..).zip(outcomes) }
        .map(|(run, (outcome, commit))| crate::status::CheckReport {
            step: format!("run-{run}"),
            run,
            command: None,
            result: CheckResult {
                outcome,
                commit: commit.to_owned(),
                ..sample_result()
            },
        })
        .collect();
    let mut other = details.checks[3].clone();
    "lint".clone_into(&mut other.result.name);
    "run-4-lint".clone_into(&mut other.step);
    details.checks.push(other);
    details.logs = (1..=4).map(|run| log(&format!("run-{run}"), run)).collect();
    details.logs.push(log("run-4-lint", 4));
    let kind = CauseKind::of_signals(&details.signals);
    super::place::of(kind, &details, &runs(4))
}

fn step(from: TaskState, trigger: Trigger) -> StateChanged {
    StateChanged::new(from, trigger, "test".to_owned()).unwrap()
}

/// The start of another run of an agent. The user talks to it only if they began a conversation.
fn again(from: TaskState, trigger: Trigger) -> Event {
    Event::StateChanged(step(from, trigger).with_retry(Retry {
        prompt: None,
        agent: "fake".to_owned(),
        interactive: trigger == Trigger::Talk,
        fix: Vec::new(),
    }))
}

/// The first cause of a task after `then`, if the gates of its first run ended with `found`.
/// `talked` says whether the user talked to the agent in the first run. Each run has the log of its
/// agent.
fn after_runs(talked: bool, found: &Event, then: Vec<Event>) -> Cause {
    let mut first = created("nook/1");
    first.interactive = talked;
    let review = Event::StateChanged(step(TaskState::Verifying, Trigger::SignalsFound));
    let mut events = vec![Event::TaskCreated(first), found.clone(), review];
    events.extend(then);
    let shown = Shown::of(events);
    let mut details = shown.details();
    details.logs = vec![
        log("agent", 1),
        log("run-2/agent", 2),
        log("run-3/agent", 3),
    ];
    let told = needs_you(&shown.task, &shown.accepted(), &details).unwrap();
    told.causes[0].clone()
}

/// The last run can be one that says nothing about why the task needs a person.
#[test]
fn what_the_agent_said_is_that_of_the_run_that_the_cause_is_from() {
    let (review, verifying) = (TaskState::NeedsReview, TaskState::Verifying);
    let nothing = signals([SignalKind::NothingChanged]);
    let found = || Event::StateChanged(step(verifying, Trigger::SignalsFound));
    let talk = || again(review, Trigger::Talk);
    let back = || {
        Event::StateChanged(StateChanged::back_to(step(
            verifying,
            Trigger::SignalsFound,
        )))
    };
    let recheck = || Event::StateChanged(step(review, Trigger::Recheck));
    let did = |unused| {
        let ended = step(TaskState::Running, Trigger::AgentSucceeded);
        Event::StateChanged(ended.with_unused(unused))
    };
    for (then, run) in [
        (vec![], 1),
        (vec![talk(), back()], 1),
        (vec![recheck(), nothing.clone(), found()], 1),
        (vec![talk(), back(), recheck(), nothing.clone(), found()], 1),
        // The gates ran after a conversation in which nothing happened, because of something else.
        (
            vec![
                talk(),
                did(Some(Unused::DidNothing)),
                nothing.clone(),
                found(),
            ],
            1,
        ),
        (vec![talk(), did(None), nothing.clone(), found()], 2),
    ] {
        for talked in [false, true] {
            let cause = after_runs(talked, &nothing, then.clone());
            assert_eq!(cause.kind, CauseKind::NothingChanged);
            // A person who talked to the agent read what it said there, so that has no message.
            let expected = match run {
                1 if !talked => Place::Message { run },
                1 => place_of("agent", 1),
                _ => place_of("run-2/agent", 2),
            };
            assert_eq!(cause.look_at, [expected], "{then:?}");
        }
    }
}

#[test]
fn an_agent_that_was_not_heard_leads_to_its_own_run() {
    let unheard = Event::SignalsFound(SignalsFound {
        signals: vec![Signal {
            kind: SignalKind::AgentUnheard,
            subject: Some(Subject::Agent { run: 1 }),
            detail: "test".to_owned(),
        }],
    });
    let ready = step(TaskState::Preparing, Trigger::PreparationSucceeded);
    let ended = step(TaskState::Running, Trigger::AgentSucceeded);
    let found = step(TaskState::Verifying, Trigger::SignalsFound);
    // The agent of the second run was heard.
    let resumed = vec![
        again(TaskState::NeedsReview, Trigger::Resume),
        Event::StateChanged(ready),
        Event::StateChanged(ended),
        unheard.clone(),
        Event::StateChanged(found),
    ];
    for (talked, expected) in [
        (false, Place::Message { run: 1 }),
        (true, place_of("agent", 1)),
    ] {
        let cause = after_runs(talked, &unheard, resumed.clone());
        assert_eq!(
            (cause.kind, cause.look_at),
            (CauseKind::Review, vec![expected])
        );
    }
}

#[test]
fn a_conversation_that_was_gone_leads_to_the_run_that_was_to_go_on_in_it() {
    let gone = step(TaskState::Preparing, Trigger::ConversationGone);
    let resumed = vec![
        again(TaskState::NeedsReview, Trigger::Resume),
        Event::StateChanged(gone.clone()),
    ];
    // Nothing happened in the third run.
    let talked = vec![
        again(TaskState::Failed, Trigger::Talk),
        Event::StateChanged(StateChanged::back_to(gone)),
    ];
    let found = signals([SignalKind::HighRisk]);
    for then in [resumed.clone(), [resumed, talked].concat()] {
        let cause = after_runs(false, &found, then);
        assert_eq!(cause.kind, CauseKind::ConversationGone);
        assert_eq!(cause.look_at, [place_of("run-2/agent", 2)]);
    }
}

#[test]
fn a_gate_with_another_result_leads_to_both_logs() {
    let both = [place_of("run-4", 4), place_of("run-1", 1)];
    assert_eq!(logs_of_runs(SignalKind::ResultChanged), both);
    let last = [place_of("run-4", 4)];
    assert_eq!(logs_of_runs(SignalKind::GateNotPassed), last);
}

#[test]
fn a_program_gets_names_that_stay() {
    let told = not_passed(&[CheckOutcome::Failed]).told().unwrap();
    let json = serde_json::to_value(&told).unwrap();
    assert_eq!(
        json["causes"][0],
        serde_json::json!({
            "kind": "gate_failed",
            "text": "a gate did not pass",
            "detail": "what was recorded",
            "over_at_ms": null,
            "look_at": [{
                "type": "log",
                "name": "the check-1",
                "run": 1,
                "files": ["/l/1/check-1.stdout", "/l/1/check-1.stderr"],
            }],
        })
    );
    assert_eq!(
        json["actions"][0],
        serde_json::json!({
            "kind": "fix",
            "command": "nook task fix 1",
            "does": "gives the agent what is wrong, with the end of the logs",
            "goes_on": true,
        })
    );
    assert_eq!(serde_json::from_value::<NeedsYou>(json).unwrap(), told);
    let at = Duration::from_millis(1_700_010_000_123);
    assert_eq!(sample_limit().ends_at, Some(std::time::UNIX_EPOCH + at));
}
