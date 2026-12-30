//! The rules hold for a small model of the scheduler and for the queue of the event store, and
//! a model with a flaw breaks them.

use std::num::NonZeroUsize;

use nook_protocol::event::{CheckStarted, Event, Retry, StateChanged, TaskCreated};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestError, TestRng, TestRunner};

use super::{Action, Fact, Subject, actions, keeps_the_rules};
use crate::records::hold::{Hold, Limits};
use crate::records::queue::Reschedule;
use crate::records::stop::StoppedBy;
use crate::records::store::EventStore;
use crate::records::store::fixture::Fixture;
use crate::records::task::TaskState::{
    Cleaned, Dropped, Error, Failed, Merged, Passed, Preparing, Queued, Running, Verifying, Waiting,
};
use crate::records::task::{TaskId, TaskState};
use crate::records::transition::Trigger;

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
    state: TaskState,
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

    fn move_to(&mut self, task: usize, to: TaskState) {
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
        after.all(|&on| matches!(self.tasks[on].state, Passed | Merged))
    }

    fn reaches(&self, task: usize, on: usize) -> bool {
        task == on
            || (!self.has(Flaw::CircleOfTwo) && { self.tasks[task].after.iter() }
                .any(|&next| self.reaches(next, on)))
    }

    fn has_slot(&self, conversation: bool) -> bool {
        let takes_slot = |task: &&ModelTask| {
            task.state.is_active() && (!task.conversation || self.has(Flaw::ConversationNeedsSlot))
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
        if self.tasks[task].state != state {
            self.move_to(task, state);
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
            if state == Waiting && is_met {
                self.move_to(task, Queued);
            } else if state == Queued && !is_met && !self.has(Flaw::QueuedStaysReady) {
                self.move_to(task, Waiting);
            }
        }
        if self.stopped {
            return;
        }
        for task in 0..self.tasks.len() {
            match self.tasks[task].state {
                Preparing if self.tasks[task].held => self.start_step(task, Running),
                Verifying if self.tasks[task].held => self.start_step(task, Verifying),
                Queued if self.has_slot(self.tasks[task].conversation) => {
                    self.move_to(task, Preparing);
                }
                _ => {}
            }
        }
    }

    fn go_on(&mut self, task: usize) {
        match self.tasks[task].state {
            _ if self.tasks[task].held => {}
            Preparing => self.start_step(task, Running),
            Running => self.start_step(task, Verifying),
            Verifying => self.move_to(task, Passed),
            _ => {}
        }
    }

    fn fail(&mut self, task: usize) -> bool {
        match self.tasks[task].state {
            _ if self.tasks[task].held => return true,
            Preparing | Running => self.move_to(task, Error),
            Verifying => self.move_to(task, Failed),
            _ => return true,
        }
        if self.has(Flaw::FailureDropsAll) {
            for other in 0..self.tasks.len() {
                if self.tasks[other].state == Waiting {
                    self.move_to(other, Dropped);
                }
            }
        }
        !self.has(Flaw::FailureKeepsSlot)
    }

    /// Starts only the gates of a task that is in one of the states `from`.
    fn check_again(&mut self, task: usize, from: &[TaskState]) {
        let has_slot = self.has_slot(false) || self.has(Flaw::RecheckWithoutSlot);
        if from.contains(&self.tasks[task].state) && has_slot && !self.stopped {
            self.tasks[task].conversation = false;
            self.start_step(task, Verifying);
        }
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
                    state: Queued,
                    created_to_talk: conversation,
                    conversation,
                    after: after.clone(),
                    held: false,
                });
                let task = self.tasks.len() - 1;
                let state = if self.is_met(task) { Queued } else { Waiting };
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
                if matches!(state_of(task), Failed | Error | Dropped) {
                    self.tasks[task].conversation = self.tasks[task].created_to_talk;
                    self.move_to(task, Queued);
                }
            }
            Action::Fix(task) => {
                if matches!(state_of(task), Passed | Failed) {
                    self.tasks[task].conversation = false;
                    self.move_to(task, Queued);
                }
            }
            Action::Recheck(task) => self.check_again(task, &[Failed, Error]),
            Action::Update(task) => self.check_again(task, &[Passed, Failed]),
            Action::Talk(task) => {
                let can_talk = matches!(state_of(task), Passed | Failed | Error);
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
                    Passed | Failed => true,
                    Error => to != Merged,
                    Waiting | Queued => to == Dropped,
                    _ => false,
                };
                if may {
                    self.move_to(task, to);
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
                    if self.tasks[task].state.is_active() {
                        self.move_to(task, Error);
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
        | Action::Fix(task)
        | Action::Recheck(task)
        | Action::Update(task)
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

/// What starts and what waits as the event store decides it for the scheduler, with the agents
/// and the gates played by the test.
struct Queue {
    store: EventStore,
    limits: Limits,
    /// The last event that was read.
    seq: u64,
    /// Whether each task was created as a conversation, and whether its last run is one.
    talks: Vec<(bool, bool)>,
    fixture: Fixture,
}

impl Queue {
    fn new(limit: usize) -> Self {
        let fixture = Fixture::new();
        Self {
            store: fixture.open(),
            limits: Limits::new(NonZeroUsize::new(limit).unwrap()),
            seq: 0,
            talks: Vec::new(),
            fixture,
        }
    }

    fn create(&mut self, conversation: bool, after: &[usize]) {
        let after: Vec<_> = after.iter().map(|&on| id_of(on)).collect();
        let created = |id: TaskId, trigger, _| {
            let (branch, worktree) = (format!("nook/{id}"), format!("/w/{id}").into());
            TaskCreated::new(trigger, branch, worktree, "the test asks".to_owned())
        };
        let store = &mut self.store;
        let made = store.request_task(&self.limits, conversation, &after, &[], created);
        // It cannot need itself or a task that does not exist yet.
        let is_possible = after.iter().all(|&on| on < id_of(self.talks.len()));
        // A conversation waits for nothing but the tasks that it needs, so it would start.
        let is_met = |&on: &TaskId| self.store.task(on).is_ok_and(|task| task.state.is_done());
        let is_refused = conversation && self.is_stopped() && after.iter().all(is_met);
        assert_eq!(made.is_ok(), is_possible && !is_refused, "{made:?}");
        if made.is_ok() {
            self.talks.push((conversation, conversation));
        }
    }

    fn is_stopped(&self) -> bool {
        self.store.stop().unwrap().is_some()
    }

    /// Starts the gates of the tasks that are Verifying, as the runs of them try to. One run
    /// has one gate.
    fn start_gates(&mut self) {
        for task in 0..self.talks.len() {
            let id = id_of(task);
            let current = self.store.task(id).unwrap();
            if current.state == Verifying && current.running_check.is_none() {
                let gate = CheckStarted {
                    name: "test".to_owned(),
                    number: 1,
                    total: 1,
                };
                let started = self.store.record_check_started(id, gate);
                assert_eq!(started.is_ok(), !self.is_stopped(), "{started:?}");
            }
        }
    }

    /// Makes the first of the changes that is possible, and returns whether one is.
    fn change(&mut self, task: usize, triggers: &[Trigger]) -> bool {
        let id = id_of(task);
        let Ok(task) = self.store.task(id) else {
            return false;
        };
        let change = triggers.iter().find_map(|&trigger| {
            StateChanged::new(task.state, trigger, "the test does it".to_owned()).ok()
        });
        change.is_some_and(|change| self.store.change_state(id, change).is_ok())
    }

    fn retry(&mut self, task: usize) {
        let Ok(state) = self.store.task(id_of(task)).map(|task| task.state) else {
            return;
        };
        let talks = self.talks[task].0;
        let change = |hold: Option<Hold>| {
            let trigger = if hold.is_none() {
                Trigger::Retry
            } else {
                Trigger::RetryAtLimit
            };
            let change = StateChanged::new(state, trigger, "again".to_owned())?;
            Ok(change.with_retry(again(talks)))
        };
        let (id, store) = (id_of(task), &mut self.store);
        let asked = store.request_retry(id, Vec::new(), &self.limits, talks, change);
        // Another task is queued in a stopped project, unless it waits for others.
        let is_refused = asked.is_err() && talks && self.is_stopped();
        let can_retry = matches!(state, Failed | Error | Dropped) && !is_refused;
        assert_eq!(asked.is_ok(), can_retry, "{asked:?}");
        if can_retry {
            self.talks[task].1 = talks;
        }
    }

    fn talk(&mut self, task: usize) {
        let Ok(state) = self.store.task(id_of(task)).map(|task| task.state) else {
            return;
        };
        if let Ok(change) = StateChanged::new(state, Trigger::Talk, "a question".to_owned()) {
            let change = change.with_retry(again(true));
            let asked = self.store.change_state(id_of(task), change);
            assert_eq!(asked.is_ok(), !self.is_stopped(), "{asked:?}");
            self.talks[task].1 |= asked.is_ok();
        }
    }

    fn fix(&mut self, task: usize) {
        let Ok(state) = self.store.task(id_of(task)).map(|task| task.state) else {
            return;
        };
        let change = |hold: Option<Hold>| {
            let trigger = if hold.is_none() {
                Trigger::Fix
            } else {
                Trigger::FixAtLimit
            };
            let change = StateChanged::new(state, trigger, "again".to_owned())?;
            Ok(change.with_retry(again(false)))
        };
        let (id, store) = (id_of(task), &mut self.store);
        let asked = store.request_retry(id, Vec::new(), &self.limits, false, change);
        assert_eq!(asked.is_ok(), matches!(state, Passed | Failed), "{asked:?}");
        if asked.is_ok() {
            self.talks[task].1 = false;
        }
    }

    /// Starts only the gates again, with `trigger`: a recheck or an update.
    fn check_again(&mut self, task: usize, trigger: Trigger) {
        let Ok(state) = self.store.task(id_of(task)).map(|task| task.state) else {
            return;
        };
        if let Ok(change) = StateChanged::new(state, trigger, "again".to_owned()) {
            // It is refused if every slot is in use.
            let store = &mut self.store;
            let asked = store.change_state_in_slot(id_of(task), Vec::new(), change, &self.limits);
            if asked.is_ok() {
                self.talks[task].1 = false;
            }
        }
    }

    /// Returns `fact` if the change was made, which it is only while the task waits to start.
    fn reschedule(&mut self, task: usize, change: &Reschedule, fact: Fact) -> Option<Fact> {
        let before = self.store.task(id_of(task)).ok()?;
        let after = self.store.reschedule(before.id, change).ok()?;
        assert!(before.state.is_pending(), "{before:?}");
        (before.after != after.after).then_some(fact)
    }

    /// Ends what ran in the daemon that crashed, as the next one does.
    fn restart(&mut self) {
        self.store = self.fixture.open();
        for task in 0..self.talks.len() {
            self.change(task, &[Trigger::DaemonCrashed]);
        }
    }

    fn facts(&mut self) -> Vec<Fact> {
        let events = self.store.events_after(self.seq, 1000).unwrap();
        let facts = events.into_iter().filter_map(|recorded| {
            self.seq = recorded.seq;
            match recorded.event {
                Event::TaskCreated(created) => Some(Fact::Created {
                    state: created.state,
                    conversation: created.interactive,
                    after: created.after.into_iter().map(index_of).collect(),
                }),
                Event::StateChanged(change) => Some(Fact::Moved {
                    task: index_of(recorded.task),
                    to: change.to,
                    conversation: self.talks[index_of(recorded.task)].1,
                }),
                Event::CheckStarted(_) => Some(Fact::GateStarted(index_of(recorded.task))),
                _ => None,
            }
        });
        facts.collect()
    }
}

fn id_of(task: usize) -> TaskId {
    TaskId::new(task as u64 + 1).unwrap()
}

fn index_of(id: TaskId) -> usize {
    usize::try_from(id.get()).unwrap() - 1
}

/// What the agent runs with again, in a conversation or not.
fn again(talks: bool) -> Retry {
    Retry {
        prompt: None,
        agent: "plain".to_owned(),
        interactive: talks,
        fix: Vec::new(),
    }
}

impl Subject for Queue {
    fn act(&mut self, action: &Action) -> Vec<Fact> {
        // What no event of a task says to the rules. It happens before the rest.
        let mut changed = None;
        match *action {
            Action::Create {
                conversation,
                ref after,
            } => self.create(conversation, after),
            Action::GoOn(task) => {
                let ends = [
                    Trigger::PreparationSucceeded,
                    Trigger::AgentSucceeded,
                    Trigger::ChecksPassed,
                ];
                self.change(task, &ends);
            }
            Action::Fail(task) => {
                let ends = [
                    Trigger::PreparationFailed,
                    Trigger::AgentFailed,
                    Trigger::CheckFailed,
                ];
                self.change(task, &ends);
            }
            Action::Retry(task) => self.retry(task),
            Action::Fix(task) => self.fix(task),
            Action::Recheck(task) => self.check_again(task, Trigger::Recheck),
            Action::Update(task) => self.check_again(task, Trigger::Update),
            Action::Talk(task) => self.talk(task),
            Action::Drop(task) => {
                self.change(task, &[Trigger::Drop]);
            }
            Action::Clean(task) => {
                self.change(task, &[Trigger::Clean, Trigger::Cancel]);
            }
            Action::Merge(task) => {
                self.change(task, &[Trigger::Merge]);
            }
            Action::Limit(limit) => {
                self.limits = Limits::new(NonZeroUsize::new(limit).unwrap());
                changed = Some(Fact::Limit(limit));
            }
            Action::Restart => self.restart(),
            Action::AddDependency { task, on } => {
                let after = vec![id_of(on)];
                let change = Reschedule {
                    after,
                    ..Reschedule::default()
                };
                changed = self.reschedule(task, &change, Fact::DependencyAdded { task, on });
            }
            Action::RemoveDependency { task, on } => {
                let not_after = vec![id_of(on)];
                let change = Reschedule {
                    not_after,
                    ..Reschedule::default()
                };
                changed = self.reschedule(task, &change, Fact::DependencyRemoved { task, on });
            }
            Action::Stop => {
                self.store.stop_project(StoppedBy::User, None).unwrap();
                changed = Some(Fact::Stopped);
            }
            Action::Resume => {
                self.store.start_project().unwrap();
                changed = Some(Fact::Resumed);
            }
        }
        self.start_gates();
        while self.store.start_next(&self.limits).unwrap().is_some() {}
        changed.into_iter().chain(self.facts()).collect()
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
    #![proptest_config(Config::with_cases(64))]

    #[test]
    fn the_queue_of_the_store_keeps_the_rules(limit in 1..4_usize, actions in actions()) {
        let kept = keeps_the_rules(&mut Queue::new(limit), limit, &actions);
        prop_assert!(kept.is_ok(), "{}", kept.unwrap_err());
    }
}

/// Neither its agent nor its gates take the slot that another task needs, but a recheck or
/// an update of it does, because nobody talks in those.
#[test]
fn a_conversation_neither_waits_for_a_slot_nor_takes_one() {
    let mut queue = Queue::new(1);
    let mut states = |action| {
        queue.act(&action);
        let tasks = queue.store.tasks().unwrap();
        tasks.iter().map(|task| task.state).collect::<Vec<_>>()
    };
    let create = |conversation| Action::Create {
        conversation,
        after: Vec::new(),
    };
    assert_eq!(states(create(false)), [Preparing]);
    assert_eq!(states(create(true)), [Preparing, Preparing]);
    assert_eq!(states(create(false)), [Preparing, Preparing, Queued]);
    states(Action::GoOn(1));
    assert_eq!(states(Action::GoOn(1)), [Preparing, Verifying, Queued]);
    // The gates of the conversation go on while another task gets the slot.
    assert_eq!(states(Action::Fail(0)), [Error, Verifying, Preparing]);
    assert_eq!(states(Action::Fail(1)), [Error, Failed, Preparing]);
    assert_eq!(states(Action::Update(1)), [Error, Failed, Preparing]);
    assert_eq!(states(Action::Recheck(1)), [Error, Failed, Preparing]);
    assert_eq!(states(Action::Fail(2)), [Error, Failed, Error]);
    assert_eq!(states(Action::Update(1)), [Error, Verifying, Error]);
    assert_eq!(states(create(false)), [Error, Verifying, Error, Queued]);
    assert_eq!(states(Action::Drop(3)), [Error, Verifying, Error, Dropped]);
    assert_eq!(states(Action::Fail(1)), [Error, Failed, Error, Dropped]);
    assert_eq!(
        states(Action::Recheck(1)),
        [Error, Verifying, Error, Dropped]
    );
    let last = states(create(false));
    assert_eq!(last, [Error, Verifying, Error, Dropped, Queued]);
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
    assert_eq!(state_after(&actions[..6]), Queued);
    assert_eq!(state_after(&actions), Waiting);
}
