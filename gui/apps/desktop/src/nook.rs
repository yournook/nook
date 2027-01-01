//! What the whole app knows: the daemon that it follows, and what the person has seen of it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task, Window};
use nook_app_model::ask::Answer;
use nook_app_model::card::{Now, TimeZone};
use nook_app_model::nook_protocol::task::Task as TaskOfNook;
use nook_app_model::notes::Notes;
use nook_app_model::review::{Reason, Review, Seen};
use nook_app_model::{Failure, Follow, LocalDaemon, Machine, MachineId, Open, Snapshot, TaskKey};

use crate::home::own_files;

/// How often what depends on the time is drawn again.
const TICK: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub enum NookEvent {
    /// These tasks began to wait for the person.
    Waiting(Vec<TaskKey>),
}

pub struct Nook {
    machine: Arc<Machine>,
    snapshot: Arc<Snapshot>,
    seen: Seen,
    /// Those on lines, for the run that they are about.
    notes: HashMap<(TaskKey, u32), Notes>,
    /// The conversations in which the person says that it is decided, each with its beginning.
    decided: HashSet<(TaskKey, SystemTime)>,
    files: PathBuf,
    /// How the person likes to look at a task.
    shows_all_details: bool,
    now: SystemTime,
    zone: TimeZone,
    _follows: [Task<()>; 2],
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
            let ticks = cx.spawn(async move |nook, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    let ticked = nook.update(cx, |nook, cx| {
                        nook.now = SystemTime::now();
                        cx.notify();
                    });
                    if ticked.is_err() {
                        return;
                    }
                }
            });
            Self {
                snapshot: machine.snapshot(),
                machine: Arc::new(machine),
                seen: Seen::read(&files.join("seen.json")),
                notes: HashMap::new(),
                decided: HashSet::new(),
                files: files.to_owned(),
                shows_all_details: false,
                now: SystemTime::now(),
                zone: TimeZone::system(),
                _follows: [follows, ticks],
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
    pub fn notes(&self, task: &TaskKey, run: u32) -> Option<&Notes> {
        self.notes.get(&(task.clone(), run))
    }

    pub fn change_notes(
        &mut self,
        task: &TaskKey,
        run: u32,
        change: impl FnOnce(&mut Notes),
        cx: &mut Context<Self>,
    ) {
        change(self.notes.entry((task.clone(), run)).or_default());
        cx.notify();
    }
}

/// Lets a thread of its own do `work`, because the daemon can take minutes to answer, and gives the
/// answer to the view if that is still there.
pub fn ask<V: 'static, T: Send + 'static>(
    work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
    then: impl FnOnce(&mut V, Answer<T>, &mut Window, &mut Context<V>) + 'static,
    window: &Window,
    cx: &Context<V>,
) {
    let machine = Arc::clone(Nook::read(cx).machine());
    let (answer, answered) = async_channel::bounded(1);
    std::thread::spawn(move || {
        // Nobody waits for it if the view is gone.
        let _ = answer.send_blocking(work(&machine));
    });
    cx.spawn_in(window, async move |view, cx| {
        if let Ok(answer) = answered.recv().await {
            // The view can be gone by now.
            let _ = view.update_in(cx, |view, window, cx| then(view, answer, window, cx));
        }
    })
    .detach();
}

/// What a request failed with, for the person.
#[must_use]
pub fn said(failure: &Failure) -> String {
    failure.says().to_owned()
}
