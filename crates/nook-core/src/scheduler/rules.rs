//! The rules that the tasks of a project keep together, checked with random actions.
//!
//! The rules are those that `formal/Nook/ProjectRules.lean` proves, see `docs/task-model.md`.
//! [`actions`] makes up what people and agents do, a [`Subject`] does it and says what happened,
//! and [`keeps_the_rules`] fails with the first rule that this breaks.
//!
//! The scheduler has no dependencies (#320) and no stopped projects (#329) yet. Each of the two
//! implements [`Subject`] for the scheduler. Until then, the tests run it for a small model and
//! for the queue of the event store.

mod tests;

use proptest::collection::vec;
use proptest::prelude::*;

use crate::task::TaskState;
use crate::task::TaskState::{Merged, Passed, Preparing, Queued, Running, Verifying};

/// The state of a task, or `None` if it waits for the tasks that it depends on, which is a
/// state that [`TaskState`] gets with #320.
pub(super) type State = Option<TaskState>;

/// What somebody does. A task is named by how many were created before it. A subject refuses an
/// action that is not possible, for example because there is no such task.
#[derive(Debug, Clone)]
pub(super) enum Action {
    Create {
        conversation: bool,
        after: Vec<usize>,
    },
    AddDependency {
        task: usize,
        on: usize,
    },
    RemoveDependency {
        task: usize,
        on: usize,
    },
    /// What runs in the task ends well: its preparation, its agent, or its gates.
    GoOn(usize),
    /// What runs in the task fails.
    Fail(usize),
    Retry(usize),
    Recheck(usize),
    /// Starts a conversation about a task that has ended.
    Talk(usize),
    Drop(usize),
    Clean(usize),
    Merge(usize),
    Stop,
    Resume,
    /// Changes `max_parallel`.
    Limit(usize),
    /// The daemon crashes, and another one starts.
    Restart,
}

/// What happened, in the order in which it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Fact {
    /// The next task was created in this state.
    Created {
        state: State,
        conversation: bool,
        after: Vec<usize>,
    },
    /// The task moved to this state. `conversation` says whether the run that it is in then is
    /// one, which it stays until it ends, so also while its gates run.
    Moved {
        task: usize,
        to: State,
        conversation: bool,
    },
    GateStarted(usize),
    DependencyAdded {
        task: usize,
        on: usize,
    },
    DependencyRemoved {
        task: usize,
        on: usize,
    },
    Stopped,
    Resumed,
    Limit(usize),
}

/// What the actions happen to.
pub(super) trait Subject {
    /// Does `action`, waits until nothing more happens because of it, and returns what
    /// happened, or nothing if the action was refused.
    fn act(&mut self, action: &Action) -> Vec<Fact>;
}

/// Actions among up to eight tasks. Those that let a task go on are frequent, so that many
/// tasks get to their end.
pub(super) fn actions() -> impl Strategy<Value = Vec<Action>> {
    let task = || 0..8_usize;
    let action = prop_oneof![
        5 => (prop::bool::weighted(0.2), vec(task(), 0..3))
            .prop_map(|(conversation, after)| Action::Create { conversation, after }),
        3 => (task(), task()).prop_map(|(task, on)| Action::AddDependency { task, on }),
        1 => (task(), task()).prop_map(|(task, on)| Action::RemoveDependency { task, on }),
        12 => task().prop_map(Action::GoOn),
        3 => task().prop_map(Action::Fail),
        2 => task().prop_map(Action::Retry),
        2 => task().prop_map(Action::Recheck),
        2 => task().prop_map(Action::Talk),
        1 => task().prop_map(Action::Drop),
        1 => task().prop_map(Action::Clean),
        1 => task().prop_map(Action::Merge),
        1 => Just(Action::Stop),
        2 => Just(Action::Resume),
        1 => (1..4_usize).prop_map(Action::Limit),
        1 => Just(Action::Restart),
    ];
    vec(action, 0..60)
}

/// Does the actions one after the other in a project without tasks, in which `limit` tasks may
/// run at once. Fails with the first rule that is broken.
pub(super) fn keeps_the_rules(
    subject: &mut impl Subject,
    limit: usize,
    actions: &[Action],
) -> Result<(), String> {
    let mut watch = Watch {
        tasks: Vec::new(),
        stopped: false,
        limit,
    };
    for (index, action) in actions.iter().enumerate() {
        let facts = subject.act(action);
        watch.judge(action, &facts).map_err(|broken| {
            format!("{broken}\nafter action {index}, {action:?}\nwith {facts:?}\nin {watch:#?}")
        })?;
    }
    Ok(())
}

/// The project as the facts describe it.
#[derive(Debug)]
struct Watch {
    tasks: Vec<Watched>,
    stopped: bool,
    limit: usize,
}

#[derive(Debug)]
struct Watched {
    state: State,
    conversation: bool,
    after: Vec<usize>,
    /// Whether it was ever Preparing.
    prepared: bool,
}

impl Watched {
    fn is_active(&self) -> bool {
        self.state.is_some_and(TaskState::is_active)
    }

    fn takes_slot(&self) -> bool {
        self.is_active() && !self.conversation
    }
}

impl Watch {
    fn judge(&mut self, action: &Action, facts: &[Fact]) -> Result<(), String> {
        let must_start = self.conversation_that_must_start(action);
        for fact in facts {
            self.take(action, fact)?;
        }
        if let Some(task) = must_start
            && !self.tasks.get(task).is_some_and(Watched::is_active)
        {
            return Err(format!(
                "rule 5: the conversation in task {task} has to wait"
            ));
        }
        if let Action::Fail(failed) = *action
            && let Some(held) = self.held_back(failed)
        {
            return Err(format!(
                "rule 2: task {held} does not start after task {failed} failed"
            ));
        }
        Ok(())
    }

    /// The task in which a person starts a conversation, if nothing may hold it up.
    fn conversation_that_must_start(&self, action: &Action) -> Option<usize> {
        let task = match action {
            Action::Create {
                conversation: true,
                after,
            } if after.iter().all(|&on| self.is_met(on)) => self.tasks.len(),
            Action::Talk(task) => {
                let state = self.tasks.get(*task)?.state?;
                let ended = state.is_finished() && !state.is_closed();
                ended.then_some(*task)?
            }
            _ => return None,
        };
        (!self.stopped).then_some(task)
    }

    /// A task that only waits for a slot although one is free, and that does not depend on
    /// `failed`.
    fn held_back(&self, failed: usize) -> Option<usize> {
        let is_free = !self.stopped && self.slots_taken() < self.limit;
        (0..self.tasks.len()).find(|&task| {
            is_free
                && self.tasks[task].state == Some(Queued)
                && self.unmet(task).is_none()
                && !self.reaches(task, failed)
        })
    }

    fn take(&mut self, action: &Action, fact: &Fact) -> Result<(), String> {
        self.check_failure_stays(action, fact)?;
        match *fact {
            Fact::Created {
                state,
                conversation,
                ref after,
            } => {
                self.tasks.push(Watched {
                    state,
                    conversation,
                    after: after.clone(),
                    prepared: state == Some(Preparing),
                });
                let task = self.tasks.len() - 1;
                self.check_circle(task)?;
                self.check_entered(task, false, false)
            }
            Fact::Moved {
                task,
                to,
                conversation,
            } => {
                let watched = &mut self.tasks[task];
                let (was_active, was_running) =
                    (watched.is_active(), watched.state == Some(Running));
                let was_waiting = watched.state.is_none();
                watched.state = to;
                watched.conversation = conversation;
                watched.prepared |= to == Some(Preparing);
                if was_waiting && to == Some(Queued) {
                    self.check_met(task)?;
                }
                self.check_entered(task, was_active, was_running)
            }
            Fact::GateStarted(task) if self.stopped => Err(format!(
                "rule 4: a gate of task {task} starts while stopped"
            )),
            Fact::GateStarted(_) => Ok(()),
            Fact::DependencyAdded { task, on } => {
                self.tasks[task].after.push(on);
                self.check_circle(task)
            }
            Fact::DependencyRemoved { task, on } => {
                self.tasks[task].after.retain(|&other| other != on);
                Ok(())
            }
            Fact::Stopped => {
                self.stopped = true;
                Ok(())
            }
            Fact::Resumed if !matches!(action, Action::Resume) => {
                Err("rule 4: the project starts again, and no person asked for it".to_owned())
            }
            Fact::Resumed => {
                self.stopped = false;
                Ok(())
            }
            Fact::Limit(limit) => {
                self.limit = limit;
                Ok(())
            }
        }
    }

    /// Checks the state that `task` has just got.
    fn check_entered(
        &self,
        task: usize,
        was_active: bool,
        was_running: bool,
    ) -> Result<(), String> {
        let watched = &self.tasks[task];
        if watched.state == Some(Preparing) {
            self.check_met(task)?;
        }
        if watched.is_active() && !watched.prepared {
            return Err(format!("rule 1: task {task} runs and was never prepared"));
        }
        // An agent that has ended leaves its changes to be committed. The gates wait.
        let starts = match watched.state {
            Some(Preparing | Running) => true,
            Some(Verifying) => !was_running,
            _ => false,
        };
        if starts && self.stopped {
            return Err(format!("rule 4: task {task} starts while stopped"));
        }
        if watched.takes_slot() && !was_active && self.slots_taken() > self.limit {
            return Err(format!("rule 5: task {task} starts without a free slot"));
        }
        Ok(())
    }

    fn check_met(&self, task: usize) -> Result<(), String> {
        self.unmet(task).map_or(Ok(()), |on| {
            Err(format!("rule 1: task {task} does not wait for task {on}"))
        })
    }

    fn check_circle(&self, task: usize) -> Result<(), String> {
        if self.reaches(task, task) {
            return Err(format!("rule 3: task {task} depends on itself"));
        }
        Ok(())
    }

    /// After a failure, the only thing that may happen to a task that does not depend on the
    /// one that failed is that it gets the slot.
    fn check_failure_stays(&self, action: &Action, fact: &Fact) -> Result<(), String> {
        let Action::Fail(failed) = *action else {
            return Ok(());
        };
        let is_touched = match *fact {
            Fact::Moved { task, to, .. } => {
                let gets_slot = to == Some(Preparing) && self.tasks[task].state == Some(Queued);
                !(gets_slot || task == failed || self.reaches(task, failed))
            }
            // An exclusive gate that has ended lets that of another task start.
            Fact::GateStarted(_) => false,
            _ => true,
        };
        if is_touched {
            return Err(format!(
                "rule 2: the failure of task {failed} causes {fact:?}"
            ));
        }
        Ok(())
    }

    fn slots_taken(&self) -> usize {
        self.tasks.iter().filter(|task| task.takes_slot()).count()
    }

    fn is_met(&self, on: usize) -> bool {
        self.tasks
            .get(on)
            .is_some_and(|task| matches!(task.state, Some(Passed | Merged)))
    }

    /// A task that `task` depends on and that is not Passed or Merged.
    fn unmet(&self, task: usize) -> Option<usize> {
        let mut after = self.tasks[task].after.iter().copied();
        after.find(|&on| !self.is_met(on))
    }

    /// Whether `task` depends on `on`, directly or through others.
    fn reaches(&self, task: usize, on: usize) -> bool {
        let mut seen = vec![false; self.tasks.len()];
        let mut next = self.tasks[task].after.clone();
        while let Some(other) = next.pop() {
            if other == on {
                return true;
            }
            if !std::mem::replace(&mut seen[other], true) {
                next.extend(&self.tasks[other].after);
            }
        }
        false
    }
}
