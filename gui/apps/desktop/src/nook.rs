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
use nook_words::say;

use crate::home::own_files;
use crate::screens::project::stopped;

#[derive(Debug, Clone)]
pub enum NookEvent {
    /// These tasks began to wait for the person.
    Waiting(Vec<TaskKey>),
    /// nook has merged these tasks by itself.
    Merged(Vec<TaskKey>),
    /// Another second is over. Only while somebody can see the window.
    Ticked,
}

pub struct Nook {
    machine: Arc<Machine>,
    snapshot: Arc<Snapshot>,
    seen: Seen,
    /// Those on lines, for the attempt that they are about.
    notes: HashMap<(TaskKey, Attempt), Notes>,
    drafts: HashMap<TaskKey, Draft>,
    /// With the event that each was in when the person decided. The answer to a decision can come
    /// before the news about it, and until then the task still looks as if it needed them.
    done: HashMap<TaskKey, u64>,
    /// Their rejection is on its way.
    rejected: HashSet<TaskKey>,
    /// How many [orders](order) have no answer yet.
    orders: usize,
    /// The conversations in which the person says that it is decided, each with its beginning.
    decided: HashSet<(TaskKey, SystemTime)>,
    files: PathBuf,
    /// How the person likes to look at a task.
    shows_all_details: bool,
    /// After a decision, for a whole round of them.
    opens_next_task: bool,
    now: SystemTime,
    zone: TimeZone,
    follows: Task<()>,
}

/// What should change about a task, until it is sent.
#[derive(Debug, Clone)]
struct Draft {
    text: String,
    /// The one that the person saw when they began to write.
    about: Attempt,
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
        let nook = cx.new(|cx: &mut Context<Self>| {
            let here = MachineId::this_computer();
            let (machine, follows) = Self::follow(here, this_mac(), way, cx);
            Self {
                snapshot: machine.snapshot(),
                machine: Arc::new(machine),
                seen: Seen::read(&files.join("seen.json")),
                notes: HashMap::new(),
                drafts: HashMap::new(),
                done: HashMap::new(),
                rejected: HashSet::new(),
                orders: 0,
                decided: HashSet::new(),
                files: files.to_owned(),
                shows_all_details: false,
                opens_next_task: false,
                now: SystemTime::now(),
                zone: TimeZone::system(),
                follows,
            }
        });
        cx.set_global(TheNook(nook.clone()));
        nook
    }

    fn follow(
        id: MachineId,
        name: &str,
        way: Arc<dyn Open>,
        cx: &Context<Self>,
    ) -> (Machine, Task<()>) {
        let (tell, told) = async_channel::bounded(1);
        let changed = move || {
            // If one is waiting already, it stands for this one too.
            let _ = tell.try_send(());
        };
        let machine = Machine::follow(id, name, way, Follow { usage: true }, changed);
        let follows = cx.spawn(async move |nook, cx| {
            while told.recv().await.is_ok() {
                if nook.update(cx, Self::take).is_err() {
                    return;
                }
            }
        });
        (machine, follows)
    }

    /// Follows this machine in place of the one before, whose connections close once nothing that
    /// was sent there waits for an answer. What the person wrote about its tasks stays.
    pub(crate) fn turn_to(
        &mut self,
        id: MachineId,
        name: &str,
        way: Arc<dyn Open>,
        cx: &mut Context<Self>,
    ) {
        let (machine, follows) = Self::follow(id, name, way, cx);
        self.snapshot = machine.snapshot();
        self.machine = Arc::new(machine);
        // Nothing that the machine before still tells comes here.
        self.follows = follows;
        cx.notify();
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.machine.snapshot();
        let waiting = snapshot.new_since(&self.snapshot);
        let merged = snapshot.merged_since(&self.snapshot);
        self.snapshot = snapshot;
        let now = Arc::clone(&self.snapshot);
        self.done.retain(|key, event| is_in(&now, key, *event));
        // Nobody can send it anymore, or find it. What is about a task that runs is there again when
        // that needs the person.
        let is_over = |key: &TaskKey| {
            { now.task(key) }.is_some_and(|task| task.state.is_done() || task.state.is_closed())
        };
        self.drafts.retain(|key, _| !is_over(key));
        self.notes.retain(|(key, _), _| !is_over(key));
        self.now = SystemTime::now();
        if !waiting.is_empty() {
            cx.emit(NookEvent::Waiting(waiting));
        }
        if !merged.is_empty() {
            cx.emit(NookEvent::Merged(merged));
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

    /// Whether the window of a task goes on to the next one that needs the person, once they have
    /// decided.
    #[must_use]
    pub fn opens_next_task(&self) -> bool {
        self.opens_next_task
    }

    pub fn open_next_task(&mut self, opens: bool, cx: &mut Context<Self>) {
        self.opens_next_task = opens;
        cx.notify();
    }

    /// What needs the person and was not decided by them just now, in the order of the board.
    #[must_use]
    pub fn left_to_decide(&self) -> Vec<TaskKey> {
        let mut waiting = self.snapshot.waiting();
        waiting.retain(|key| !self.done.contains_key(key));
        waiting
    }

    /// The decision about the task in this state was done.
    pub fn note_done(&mut self, task: &TaskKey, state_event: u64) {
        if is_in(&self.snapshot, task, state_event) {
            self.done.insert(task.clone(), state_event);
        }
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
        self.drafts.get(task).map_or("", |draft| &draft.text)
    }

    /// Whether the person wrote something about the last run of the task and did not send it.
    #[must_use]
    pub fn has_written(&self, task: &TaskKey) -> bool {
        let runs = self.snapshot.task(task).map(|task| task.runs);
        // Nobody knows here how often that one has run by now.
        let is_last = |attempt: &Attempt| self.is_elsewhere(task) || Some(attempt.run) == runs;
        let mut notes = self.notes.iter();
        !self.draft(task).trim().is_empty()
            || notes
                .any(|((of, attempt), notes)| of == task && is_last(attempt) && !notes.is_empty())
    }

    fn is_elsewhere(&self, task: &TaskKey) -> bool {
        task.machine != self.snapshot.machine
    }

    /// The same about any task that is still there. This is the first of them.
    #[must_use]
    pub fn unsent(&self) -> Option<&TaskKey> {
        let with_notes = self.notes.keys().map(|(task, _)| task);
        let tasks = self.drafts.keys().chain(with_notes);
        let can_be_sent =
            |task: &&TaskKey| self.is_elsewhere(task) || self.snapshot.task(task).is_some();
        let tasks = tasks.filter(can_be_sent);
        tasks.filter(|task| self.has_written(task)).min()
    }

    /// Whether something that the person decided has no answer yet.
    #[must_use]
    pub fn is_sending(&self) -> bool {
        self.orders > 0
    }

    /// Whether the [draft](Self::draft) was begun in a run before `now`.
    #[must_use]
    pub fn is_draft_old(&self, task: &TaskKey, now: &Attempt) -> bool {
        let draft = self.drafts.get(task);
        draft.is_some_and(|draft| draft.about.run < now.run)
    }

    /// What goes on with an older text is still about the older attempt.
    pub fn keep_draft(
        &mut self,
        task: &TaskKey,
        about: &Attempt,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if self.draft(task) == text {
            return;
        }
        if text.is_empty() {
            self.drafts.remove(task);
        } else if let Some(draft) = self.drafts.get_mut(task) {
            text.clone_into(&mut draft.text);
        } else {
            let (text, about) = (text.to_owned(), about.clone());
            self.drafts.insert(task.clone(), Draft { text, about });
        }
        cx.notify();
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

#[must_use]
pub fn this_mac() -> &'static str {
    say!("This Mac")
}

fn is_in(snapshot: &Snapshot, task: &TaskKey, state_event: u64) -> bool {
    { snapshot.task(task) }.is_some_and(|task| task.state_event == state_event)
}

/// Lets a thread of its own do `work`, because the daemon can take minutes to answer, and gives the
/// answer to the view. Nobody waits for it if the view is gone.
pub fn ask<V: 'static, T: Send + 'static>(
    work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
    then: impl FnOnce(&mut V, Answer<T>, &mut Window, &mut Context<V>) + 'static,
    window: &Window,
    cx: &Context<V>,
) {
    let then = |view: &WeakEntity<V>, answer, window: Option<&mut Window>, cx: &mut App| {
        if let Some(window) = window {
            let _ = view.update(cx, |view, cx| then(view, answer, window, cx));
        }
    };
    send(work, then, window, cx);
}

/// As [`ask`], for what the person decided: the answer comes also if the view is gone, and if the
/// window is.
pub fn order<V: 'static, T: Send + 'static>(
    work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
    then: impl FnOnce(&WeakEntity<V>, Answer<T>, Option<&mut Window>, &mut App) + 'static,
    window: &Window,
    cx: &mut Context<V>,
) {
    let nook = Nook::of(cx);
    nook.update(cx, |nook, _| nook.orders += 1);
    let then = move |view: &WeakEntity<V>, answer, window: Option<&mut Window>, cx: &mut App| {
        nook.update(cx, |nook, _| nook.orders -= 1);
        then(view, answer, window, cx);
    };
    send(work, then, window, cx);
}

fn send<V: 'static, T: Send + 'static>(
    work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
    then: impl FnOnce(&WeakEntity<V>, Answer<T>, Option<&mut Window>, &mut App) + 'static,
    window: &Window,
    cx: &Context<V>,
) {
    let machine = Arc::clone(Nook::read(cx).machine());
    let (answer, answered) = async_channel::bounded(1);
    std::thread::spawn(move || {
        // The app can be closing.
        let _ = answer.send_blocking(work(&machine));
    });
    let window = window.window_handle();
    cx.spawn(async move |view, cx| {
        let Ok(answer) = answered.recv().await else {
            return;
        };
        let mut left = Some((then, answer));
        let mut end = |window: Option<&mut Window>, cx: &mut App| {
            if let Some((then, answer)) = left.take() {
                then(&view, answer, window, cx);
            }
        };
        if window
            .update(cx, |_, window, cx| end(Some(window), cx))
            .is_err()
        {
            cx.update(|cx| end(None, cx));
        }
    })
    .detach();
}

/// What a request failed with, for the person.
#[must_use]
pub fn said(failure: &Failure) -> String {
    failure.says().to_owned()
}
