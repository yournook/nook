//! The rules hold for a small model of the scheduler and for the queue of the event store, and
//! a model with a flaw breaks them.

use std::num::NonZeroUsize;

use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestError, TestRng, TestRunner};

use super::{Action, Fact, State, Subject, actions, keeps_the_rules};
use crate::event::{Event, StateChanged};
use crate::store::EventStore;
use crate::store::fixture::{Fixture, created};
use crate::task::TaskState::{
    Cleaned, Dropped, Error, Failed, Merged, Passed, Preparing, Queued, Running, Verifying,
};
use crate::task::{TaskId, TaskState};
use crate::transition::Trigger;

/// What a scheduler could get wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flaw {
    /// A dependency that was Passed runs again, and the task that is already queued starts.
    QueuedStaysReady,
    /// A failure gives up every task that waits.
    FailureDropsAll,
    /// A failure starts no other task in the slot.
    FailureKeepsSlot,
    /// Only a task that depends on itself directly is refused.
    CircleOfTwo,
    /// The gates start when the agent ends, also in a stopped project.
    GatesWhileStopped,
    /// The next daemon does not know that the project was stopped.
    RestartForgetsStop,
    /// A recheck starts also if every slot is in use.
    RecheckWithoutSlot,
    /// A conversation waits for a slot like every other task.
    ConversationNeedsSlot,
}

#[derive(Debug)]
struct ModelTask {
    state: State,
    created_to_talk: bool,
    conversation: bool,
    after: Vec<usize>,
    /// Whether the agent or the gate of the state could not start, because the project is
    /// stopped.
    held: bool,
}

/// A project in memory, which does what the rules leave open in the simplest way.
#[derive(Debug)]
struct Model {
    tasks: Vec<ModelTask>,
    stopped: bool,
    limit: usize,
    flaw: Option<Flaw>,
    facts: Vec<Fact>,
}

impl Model {
    fn new(limit: usize, flaw: Option<Flaw>) -> Self {
        Self {
            tasks: Vec::new(),
            stopped: false,
            limit,
            flaw,
            facts: Vec::new(),
        }
    }

    fn has(&self, flaw: Flaw) -> bool {
        self.flaw == Some(flaw)
    }

    fn move_to(&mut self, task: usize, to: State) {
        let moved = &mut self.tasks[task];
        moved.state = to;
        moved.held = false;
        let conversation = moved.conversation;
        self.facts.push(Fact::Moved {
            task,
            to,
            conversation,
        });
    }

    fn is_met(&self, task: usize) -> bool {
        let mut after = self.tasks[task].after.iter();
        after.all(|&on| matches!(self.tasks[on].state, Some(Passed | Merged)))
    }

    fn reaches(&self, task: usize, on: usize) -> bool {
        task == on
            || (!self.has(Flaw::CircleOfTwo) && { self.tasks[task].after.iter() }
                .any(|&next| self.reaches(next, on)))
    }

    fn has_slot(&self, conversation: bool) -> bool {
        let takes_slot = |task: &&ModelTask| {
            task.state.is_some_and(TaskState::is_active)
                && (!task.conversation || self.has(Flaw::ConversationNeedsSlot))
        };
        (conversation && !self.has(Flaw::ConversationNeedsSlot))
            || self.tasks.iter().filter(takes_slot).count() < self.limit
    }

    /// Goes on with `task` in `state`, whose agent or gate starts unless the project is stopped.
    fn start_step(&mut self, task: usize, state: TaskState) {
        if state == Running && self.stopped {
            self.tasks[task].held = true;
            return;
        }
        if self.tasks[task].state != Some(state) {
            self.move_to(task, Some(state));
        }
        if state == Verifying {
            if self.stopped && !self.has(Flaw::GatesWhileStopped) {
                self.tasks[task].held = true;
            } else {
                self.tasks[task].held = false;
                self.facts.push(Fact::GateStarted(task));
            }
        }
    }

    /// Lets every task go on that nothing holds up anymore.
    fn settle(&mut self) {
        for task in 0..self.tasks.len() {
            let (state, is_met) = (self.tasks[task].state, self.is_met(task));
            if state.is_none() && is_met {
                self.move_to(task, Some(Queued));
            } else if state == Some(Queued) && !is_met && !self.has(Flaw::QueuedStaysReady) {
                self.move_to(task, None);
            }
        }
        if self.stopped {
            return;
        }
        for task in 0..self.tasks.len() {
            match self.tasks[task].state {
                Some(Preparing) if self.tasks[task].held => self.start_step(task, Running),
                Some(Verifying) if self.tasks[task].held => self.start_step(task, Verifying),
                Some(Queued) if self.has_slot(self.tasks[task].conversation) => {
                    self.move_to(task, Some(Preparing));
                }
                _ => {}
            }
        }
    }

    fn go_on(&mut self, task: usize) {
        match self.tasks[task].state {
            _ if self.tasks[task].held => {}
            Some(Preparing) => self.start_step(task, Running),
            Some(Running) => self.start_step(task, Verifying),
            Some(Verifying) => self.move_to(task, Some(Passed)),
            _ => {}
        }
    }

    fn fail(&mut self, task: usize) -> bool {
        match self.tasks[task].state {
            _ if self.tasks[task].held => return true,
            Some(Preparing | Running) => self.move_to(task, Some(Error)),
            Some(Verifying) => self.move_to(task, Some(Failed)),
            _ => return true,
        }
        if self.has(Flaw::FailureDropsAll) {
            for other in 0..self.tasks.len() {
                if self.tasks[other].state.is_none() {
                    self.move_to(other, Some(Dropped));
                }
            }
        }
        !self.has(Flaw::FailureKeepsSlot)
    }

    /// Does the action, which names only tasks that exist, and returns whether other tasks may
    /// go on after it.
    fn act_now(&mut self, action: &Action) -> bool {
        let state_of = |task: usize| self.tasks[task].state;
        match *action {
            Action::Create {
                conversation,
                ref after,
            } => {
                self.tasks.push(ModelTask {
                    state: Some(Queued),
                    created_to_talk: conversation,
                    conversation,
                    after: after.clone(),
                    held: false,
                });
                let task = self.tasks.len() - 1;
                let state = self.is_met(task).then_some(Queued);
                self.tasks[task].state = state;
                self.facts.push(Fact::Created {
                    state,
                    conversation,
                    after: after.clone(),
                });
            }
            Action::AddDependency { task, on } => {
                if !self.reaches(on, task) {
                    self.tasks[task].after.push(on);
                    self.facts.push(Fact::DependencyAdded { task, on });
                }
            }
            Action::RemoveDependency { task, on } => {
                self.tasks[task].after.retain(|&other| other != on);
                self.facts.push(Fact::DependencyRemoved { task, on });
            }
            Action::GoOn(task) => self.go_on(task),
            Action::Fail(task) => return self.fail(task),
            Action::Retry(task) => {
                if matches!(state_of(task), Some(Failed | Error | Dropped)) {
                    self.tasks[task].conversation = self.tasks[task].created_to_talk;
                    self.move_to(task, Some(Queued));
                }
            }
            Action::Recheck(task) => {
                let has_slot = self.has_slot(false) || self.has(Flaw::RecheckWithoutSlot);
                if matches!(state_of(task), Some(Failed | Error)) && has_slot && !self.stopped {
                    self.tasks[task].conversation = false;
                    self.start_step(task, Verifying);
                }
            }
            Action::Talk(task) => {
                let can_talk = matches!(state_of(task), Some(Passed | Failed | Error));
                if can_talk && !self.stopped && self.has_slot(true) {
                    self.tasks[task].conversation = true;
                    self.start_step(task, Running);
                }
            }
            Action::Drop(task) | Action::Clean(task) | Action::Merge(task) => {
                let to = match action {
                    Action::Drop(_) => Dropped,
                    Action::Clean(_) => Cleaned,
                    _ => Merged,
                };
                let may = match state_of(task) {
                    Some(Passed | Failed) => true,
                    Some(Error) => to != Merged,
                    None | Some(Queued) => to == Dropped,
                    _ => false,
                };
                if may {
                    self.move_to(task, Some(to));
                }
            }
            Action::Stop => {
                self.stopped = true;
                self.facts.push(Fact::Stopped);
            }
            Action::Resume => {
                self.stopped = false;
                self.facts.push(Fact::Resumed);
            }
            Action::Limit(limit) => {
                self.limit = limit;
                self.facts.push(Fact::Limit(limit));
            }
            Action::Restart => {
                for task in 0..self.tasks.len() {
                    if self.tasks[task].state.is_some_and(TaskState::is_active) {
                        self.move_to(task, Some(Error));
                    }
                }
                if self.has(Flaw::RestartForgetsStop) {
                    self.stopped = false;
                }
            }
        }
        true
    }
}

/// The tasks that the action is about.
fn named(action: &Action) -> Vec<usize> {
    match action {
        Action::Create { after, .. } => after.clone(),
        Action::AddDependency { task, on } | Action::RemoveDependency { task, on } => {
            vec![*task, *on]
        }
        Action::GoOn(task)
        | Action::Fail(task)
        | Action::Retry(task)
        | Action::Recheck(task)
        | Action::Talk(task)
        | Action::Drop(task)
        | Action::Clean(task)
        | Action::Merge(task) => vec![*task],
        Action::Stop | Action::Resume | Action::Limit(_) | Action::Restart => Vec::new(),
    }
}

impl Subject for Model {
    fn act(&mut self, action: &Action) -> Vec<Fact> {
        let exists = |task: &usize| *task < self.tasks.len();
        if named(action).iter().all(exists) && self.act_now(action) {
            self.settle();
        }
        std::mem::take(&mut self.facts)
    }
}

/// The queue and the slots as the event store decides about them, with the tasks played by the
/// test. It refuses what the store has no request for yet.
struct Queue {
    store: EventStore,
    limit: NonZeroUsize,
    /// The last event that was read.
    seq: u64,
    _fixture: Fixture,
}

impl Queue {
    fn new(limit: usize) -> Self {
        let fixture = Fixture::new();
        Self {
            store: fixture.open(),
            limit: NonZeroUsize::new(limit).unwrap(),
            seq: 0,
            _fixture: fixture,
        }
    }

    fn change(&mut self, task: usize, triggers: &[Trigger]) {
        let id = id_of(task);
        let Ok(task) = self.store.task(id) else {
            return;
        };
        let changes = triggers.iter().filter_map(|&trigger| {
            StateChanged::new(task.state, trigger, "the test does it".to_owned()).ok()
        });
        if let Some(change) = changes.into_iter().next() {
            self.store.change_state(id, change).unwrap();
        }
    }

    fn retry(&mut self, task: usize) {
        let Ok(state) = self.store.task(id_of(task)).map(|task| task.state) else {
            return;
        };
        let asked = self
            .store
            .request_retry(id_of(task), self.limit, |may_start| {
                let trigger = if may_start {
                    Trigger::Retry
                } else {
                    Trigger::RetryAtLimit
                };
                StateChanged::new(state, trigger, "again".to_owned())
            });
        let can_retry = matches!(state, Failed | Error | Dropped);
        assert_eq!(asked.is_ok(), can_retry, "{asked:?}");
    }

    fn recheck(&mut self, task: usize) {
        let Ok(state) = self.store.task(id_of(task)).map(|task| task.state) else {
            return;
        };
        if let Ok(change) = StateChanged::new(state, Trigger::Recheck, "again".to_owned()) {
            // It is refused if every slot is in use.
            let _ = self
                .store
                .change_state_in_slot(id_of(task), change, self.limit);
        }
    }

    fn facts(&mut self) -> Vec<Fact> {
        let events = self.store.events_after(self.seq, 1000).unwrap();
        let facts = events.into_iter().filter_map(|recorded| {
            self.seq = recorded.seq;
            match recorded.event {
                Event::TaskCreated(created) => Some(Fact::Created {
                    state: Some(created.state),
                    conversation: created.interactive,
                    after: Vec::new(),
                }),
                Event::StateChanged(change) => Some(Fact::Moved {
                    task: usize::try_from(recorded.task.get()).unwrap() - 1,
                    to: Some(change.to),
                    conversation: false,
                }),
                _ => None,
            }
        });
        facts.collect()
    }
}

fn id_of(task: usize) -> TaskId {
    TaskId::new(task as u64 + 1).unwrap()
}

impl Subject for Queue {
    fn act(&mut self, action: &Action) -> Vec<Fact> {
        let mut limit_changed = None;
        match *action {
            Action::Create {
                conversation,
                ref after,
            } if after.is_empty() => {
                let request = |id: TaskId, trigger| {
                    let mut new = created(&format!("nook/{id}"));
                    new.interactive = conversation;
                    new.state = if trigger == Trigger::Run {
                        Preparing
                    } else {
                        Queued
                    };
                    Ok(new)
                };
                self.store.request_task(self.limit, request).unwrap();
            }
            Action::GoOn(task) => self.change(
                task,
                &[
                    Trigger::PreparationSucceeded,
                    Trigger::AgentSucceeded,
                    Trigger::ChecksPassed,
                ],
            ),
            Action::Fail(task) => self.change(
                task,
                &[
                    Trigger::PreparationFailed,
                    Trigger::AgentFailed,
                    Trigger::CheckFailed,
                ],
            ),
            Action::Retry(task) => self.retry(task),
            Action::Recheck(task) => self.recheck(task),
            Action::Drop(task) => self.change(task, &[Trigger::Drop]),
            Action::Clean(task) => self.change(task, &[Trigger::Clean]),
            Action::Merge(task) => self.change(task, &[Trigger::Merge]),
            Action::Limit(limit) => {
                self.limit = NonZeroUsize::new(limit).unwrap();
                limit_changed = Some(Fact::Limit(limit));
            }
            _ => {}
        }
        while self.store.start_next(self.limit).unwrap().is_some() {}
        limit_changed.into_iter().chain(self.facts()).collect()
    }
}

proptest! {
    #[test]
    fn a_model_of_the_scheduler_keeps_the_rules(limit in 1..4_usize, actions in actions()) {
        let kept = keeps_the_rules(&mut Model::new(limit, None), limit, &actions);
        prop_assert!(kept.is_ok(), "{}", kept.unwrap_err());
    }
}

proptest! {
    // Every case has a database of its own.
    #![proptest_config(Config::with_cases(32))]

    /// Without conversations, see [`a_conversation_waits_for_a_slot_until_the_queue_knows_it`].
    #[test]
    fn the_queue_of_the_store_keeps_the_rules(limit in 1..4_usize, mut actions in actions()) {
        for action in &mut actions {
            if let Action::Create { conversation, after } = action {
                *conversation = false;
                after.clear();
            }
        }
        actions.retain(|action| !matches!(action, Action::Talk(_)));
        let kept = keeps_the_rules(&mut Queue::new(limit), limit, &actions);
        prop_assert!(kept.is_ok(), "{}", kept.unwrap_err());
    }
}

/// The store counts a conversation like every other task, which rule 5 forbids. #320 changes
/// that, and then the test above can have conversations too.
#[test]
fn a_conversation_waits_for_a_slot_until_the_queue_knows_it() {
    let create = |conversation| Action::Create {
        conversation,
        after: Vec::new(),
    };
    let broken = keeps_the_rules(&mut Queue::new(1), 1, &[create(false), create(true)]);
    let broken = broken.unwrap_err();
    assert!(
        broken.starts_with("rule 5: the conversation in task 1 has to wait"),
        "{broken}"
    );
}

/// Otherwise the rules could hold because the actions never get to where they matter.
#[test]
fn random_actions_find_every_flaw() {
    for (flaw, rule) in [
        (Flaw::QueuedStaysReady, "rule 1"),
        (Flaw::FailureDropsAll, "rule 2"),
        (Flaw::FailureKeepsSlot, "rule 2"),
        (Flaw::CircleOfTwo, "rule 3"),
        (Flaw::GatesWhileStopped, "rule 4"),
        (Flaw::RestartForgetsStop, "rule 4"),
        (Flaw::RecheckWithoutSlot, "rule 5"),
        (Flaw::ConversationNeedsSlot, "rule 5"),
    ] {
        let mut runner = TestRunner::new_with_rng(
            Config {
                cases: 2000,
                failure_persistence: None,
                ..Config::default()
            },
            TestRng::deterministic_rng(RngAlgorithm::ChaCha),
        );
        let found = runner.run(&(1..4_usize, actions()), |(limit, actions)| {
            keeps_the_rules(&mut Model::new(limit, Some(flaw)), limit, &actions)
                .map_err(TestCaseError::fail)
        });
        let Err(TestError::Fail(broken, _)) = found else {
            panic!("{flaw:?} is not found: {found:?}");
        };
        assert!(broken.message().starts_with(rule), "{flaw:?}: {broken}");
    }
}

/// The case that a scheduler gets wrong if it looks at the dependencies only when a task leaves
/// Waiting: the dependency was Passed, and runs again while the task is in the queue.
#[test]
fn a_queued_task_waits_again_once_a_dependency_runs_again() {
    let task = |after| Action::Create {
        conversation: false,
        after,
    };
    let actions = [
        task(vec![]),
        Action::GoOn(0),
        Action::GoOn(0),
        Action::GoOn(0),
        // It takes the only slot, so the next one is queued.
        task(vec![]),
        task(vec![0]),
        Action::Talk(0),
    ];
    let state_after = |actions: &[Action]| {
        let mut model = Model::new(1, None);
        assert_eq!(keeps_the_rules(&mut model, 1, actions), Ok(()));
        model.tasks[2].state
    };
    assert_eq!(state_after(&actions[..6]), Some(Queued));
    assert_eq!(state_after(&actions), None);
}
