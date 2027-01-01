//! What the whole app knows: the daemon that it follows, and what the person has seen of it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task, WeakEntity, Window};
use nook_app_model::ask::Answer;
use nook_app_model::card::{Card, Now, TimeZone};
use nook_app_model::nook_client::text::quiet;
use nook_app_model::nook_protocol::stop::Stop;
use nook_app_model::nook_protocol::task::Task as TaskOfNook;
use nook_app_model::notes::Notes;
use nook_app_model::review::{Attempt, Reason, Review, Seen};
use nook_app_model::usage::whole;
use nook_app_model::{Failure, Follow, LocalDaemon, Machine, MachineId, Open, Snapshot, TaskKey};

use crate::home::own_files;
use crate::screens::project::stopped;

#[derive(Debug, Clone)]
pub enum NookEvent {
    /// These tasks began to wait for the person.
    Waiting(Vec<TaskKey>),
    /// Another second is over. Only while somebody can see the window.
    Ticked,
}

pub struct Nook {
    machine: Arc<Machine>,
    snapshot: Arc<Snapshot>,
    seen: Seen,
    /// Those on lines, for the attempt that they are about.
    notes: HashMap<(TaskKey, Attempt), Notes>,
    /// What should change, until it is sent.
    drafts: HashMap<TaskKey, String>,
    /// Their rejection is on its way.
    rejected: HashSet<TaskKey>,
    /// The conversations in which the person says that it is decided, each with its beginning.
    decided: HashSet<(TaskKey, SystemTime)>,
    files: PathBuf,
    /// How the person likes to look at a task.
    shows_all_details: bool,
    now: SystemTime,
    zone: TimeZone,
    _follows: Task<()>,
}

/// What a person wrote about an attempt, at the moment of sending.
#[derive(Debug, Clone)]
pub struct Rejection {
    pub task: TaskKey,
    pub attempt: Attempt,
    pub notes: Notes,
    pub text: String,
}

impl Rejection {
    /// The notes on lines, and what was written below them.
    #[must_use]
    pub fn reason(&self) -> String {
        let notes = self.notes.reason();
        let parts = [notes.as_str(), self.text.trim()];
        let parts = parts.into_iter().filter(|part| !part.is_empty());
        parts.collect::<Vec<_>>().join("\n")
    }
}

struct TheNook(Entity<Nook>);

impl Global for TheNook {}

impl EventEmitter<NookEvent> for Nook {}

impl Nook {
    /// Follows the daemon of the person with this home directory.
    pub fn start(home: &Path, cx: &mut App) -> Entity<Self> {
        Self::start_with(Arc::new(LocalDaemon::new(home)), &own_files(home), cx)
    }

    pub fn start_with(way: Arc<dyn Open>, files: &Path, cx: &mut App) -> Entity<Self> {
        let (tell, told) = async_channel::bounded(1);
        let changed = move || {
            // If one is waiting already, it stands for this one too.
            let _ = tell.try_send(());
        };
        let machine = Machine::follow(
            MachineId::this_computer(),
            "This Mac",
            way,
            Follow { usage: true },
            changed,
        );
        let nook = cx.new(|cx: &mut Context<Self>| {
            let follows = cx.spawn(async move |nook, cx| {
                while told.recv().await.is_ok() {
                    if nook.update(cx, Self::take).is_err() {
                        return;
                    }
                }
            });
            Self {
                snapshot: machine.snapshot(),
                machine: Arc::new(machine),
                seen: Seen::read(&files.join("seen.json")),
                notes: HashMap::new(),
                drafts: HashMap::new(),
                rejected: HashSet::new(),
                decided: HashSet::new(),
                files: files.to_owned(),
                shows_all_details: false,
                now: SystemTime::now(),
                zone: TimeZone::system(),
                _follows: follows,
            }
        });
        cx.set_global(TheNook(nook.clone()));
        nook
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.machine.snapshot();
        let waiting = snapshot.new_since(&self.snapshot);
        self.snapshot = snapshot;
        self.now = SystemTime::now();
        if !waiting.is_empty() {
            cx.emit(NookEvent::Waiting(waiting));
        }
        cx.notify();
    }

    /// Returns whether a text on the board or about a task is another one now, such as an age.
    pub(crate) fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let before = std::mem::replace(&mut self.now, SystemTime::now());
        cx.emit(NookEvent::Ticked);
        let before = Now {
            at: before,
            zone: &self.zone,
        };
        let now = self.now();
        let of_task = |task: &TaskOfNook| {
            Card::of(task, before) != Card::of(task, now)
                || quiet(task.activity, before.at) != quiet(task.activity, now.at)
        };
        let of_stop = |stop: &Stop| stopped("", stop, before) != stopped("", stop, now);
        let mut projects = self.snapshot.projects.iter();
        let mut usages = { self.snapshot.usage.iter() }.flat_map(|usage| usage.usages.iter());
        projects.any(|project| project.stop().is_some_and(of_stop) || project.tasks().any(of_task))
            || usages.any(|usage| whole(usage, before.at) != whole(usage, now.at))
    }

    #[must_use]
    pub fn of(cx: &App) -> Entity<Self> {
        cx.global::<TheNook>().0.clone()
    }

    #[must_use]
    pub fn read(cx: &App) -> &Self {
        cx.global::<TheNook>().0.read(cx)
    }

    #[must_use]
    pub fn snapshot(&self) -> &Arc<Snapshot> {
        &self.snapshot
    }

    #[must_use]
    pub fn machine(&self) -> &Arc<Machine> {
        &self.machine
    }

    #[must_use]
    pub fn now(&self) -> Now<'_> {
        Now {
            at: self.now,
            zone: &self.zone,
        }
    }

    #[must_use]
    pub fn files(&self) -> &Path {
        &self.files
    }

    #[must_use]
    pub fn shows_all_details(&self) -> bool {
        self.shows_all_details
    }

    pub fn show_all_details(&mut self, shows: bool, cx: &mut Context<Self>) {
        self.shows_all_details = shows;
        cx.notify();
    }

    #[must_use]
    pub fn is_decided(&self, key: &TaskKey, task: &TaskOfNook) -> bool {
        task.is_talking() && self.decided.contains(&(key.clone(), task.state_since))
    }

    pub fn decide(
        &mut self,
        key: &TaskKey,
        task: &TaskOfNook,
        is_decided: bool,
        cx: &mut Context<Self>,
    ) {
        let conversation = (key.clone(), task.state_since);
        if is_decided {
            self.decided.insert(conversation);
        } else {
            self.decided.remove(&conversation);
        }
        cx.notify();
    }

    #[must_use]
    pub fn has_seen(&self, task: &TaskKey, review: &Review, reason: &Reason) -> bool {
        self.seen.has(task, review, reason)
    }

    #[must_use]
    pub fn left_to_see(&self, task: &TaskKey, review: &Review) -> usize {
        self.seen.left(task, review)
    }

    /// As soon as the evidence of the reason is on the screen.
    pub fn note_seen(
        &mut self,
        task: &TaskKey,
        review: &Review,
        reason: &Reason,
        cx: &mut Context<Self>,
    ) {
        if self.seen.note(task, review, reason) {
            // If it cannot be kept, the person looks once more after the next start.
            let _ = self.seen.write(&self.files.join("seen.json"));
            cx.notify();
        }
    }

    #[must_use]
    pub fn notes(&self, task: &TaskKey, attempt: &Attempt) -> Option<&Notes> {
        self.notes.get(&(task.clone(), attempt.clone()))
    }

    pub fn change_notes(
        &mut self,
        task: &TaskKey,
        attempt: &Attempt,
        change: impl FnOnce(&mut Notes),
        cx: &mut Context<Self>,
    ) {
        let of = (task.clone(), attempt.clone());
        change(self.notes.entry(of).or_default());
        cx.notify();
    }

    /// What should change about the task, as far as it is written.
    #[must_use]
    pub fn draft(&self, task: &TaskKey) -> &str {
        self.drafts.get(task).map_or("", String::as_str)
    }

    pub fn keep_draft(&mut self, task: &TaskKey, text: &str) {
        if text.is_empty() {
            self.drafts.remove(task);
        } else {
            self.drafts.insert(task.clone(), text.to_owned());
        }
    }

    #[must_use]
    pub fn is_rejected(&self, task: &TaskKey) -> bool {
        self.rejected.contains(task)
    }

    /// Returns whether it is the first time.
    pub fn begin_rejection(&mut self, task: &TaskKey, cx: &mut Context<Self>) -> bool {
        cx.notify();
        self.rejected.insert(task.clone())
    }

    /// What was sent is not written anymore, and everything else is: what was added since, and what
    /// is for another task.
    pub fn end_rejection(&mut self, sent: &Rejection, is_done: bool, cx: &mut Context<Self>) {
        self.rejected.remove(&sent.task);
        if is_done {
            let of = (sent.task.clone(), sent.attempt.clone());
            if self.notes.get(&of) == Some(&sent.notes) {
                self.notes.remove(&of);
            }
            if self.draft(&sent.task) == sent.text {
                self.drafts.remove(&sent.task);
            }
        }
        cx.notify();
    }
}

/// Lets a thread of its own do `work`, because the daemon can take minutes to answer, and gives the
/// answer to the view. Nobody waits for it if the view is gone.
pub fn ask<V: 'static, T: Send + 'static>(
    work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
    then: impl FnOnce(&mut V, Answer<T>, &mut Window, &mut Context<V>) + 'static,
    window: &Window,
    cx: &Context<V>,
) {
    let then = |view: &WeakEntity<V>, answer, window: &mut Window, cx: &mut App| {
        let _ = view.update(cx, |view, cx| then(view, answer, window, cx));
    };
    order(work, then, window, cx);
}

/// As [`ask`], for what the person decided: the answer comes also if the view is gone.
pub fn order<V: 'static, T: Send + 'static>(
    work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
    then: impl FnOnce(&WeakEntity<V>, Answer<T>, &mut Window, &mut App) + 'static,
    window: &Window,
    cx: &Context<V>,
) {
    let machine = Arc::clone(Nook::read(cx).machine());
    let (answer, answered) = async_channel::bounded(1);
    std::thread::spawn(move || {
        // The app can be closing.
        let _ = answer.send_blocking(work(&machine));
    });
    cx.spawn_in(window, async move |view, cx| {
        if let Ok(answer) = answered.recv().await {
            // The window can be closed by now.
            let _ = cx.update(|window, cx| then(&view, answer, window, cx));
        }
    })
    .detach();
}

/// What a request failed with, for the person.
#[must_use]
pub fn said(failure: &Failure) -> String {
    failure.says().to_owned()
}
