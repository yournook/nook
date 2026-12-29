//! The process groups that the steps of an earlier daemon had, of which one may still run.
//!
//! A record says only which ID a group had. The group can have ended since, also long ago if it was
//! that of a teardown, and its ID can be that of another one by then, such as a shell of a person
//! that works in the worktree. So there are three answers, see [`Proof`].
//!
//! **Proven.** The group is stopped. No other group gets the ID while a process of the first one is
//! left in it or in the session of its leader, so one process proves the others:
//!
//! - The process that leads it is the one that Nook started, which its ID and the time of its start
//!   tell ([`ProcessGroupStarted::leader_started`](crate::event::ProcessGroupStarted)).
//! - Or a process of it has the environment of the task.
//! - Or a process of it has the file open that everything inherits from the step
//!   ([`ProcessGroupStarted::mark`](crate::event::ProcessGroupStarted)). An agent on a terminal
//!   gets a hangup when the daemon dies, so it has often ended, and only its jobs are left.
//!
//! Each signal comes right after a list of the processes that proves the group again. One of them
//! that was in it when it was proven, and still is, is enough. If the processes cannot be listed, the
//! proof is kept for the record, but nothing gets a signal until a list proves the group again.
//!
//! A signal can end what proved the group, and leave a process that ignores it. Nobody may know the start
//! of that one: before a signal, nobody waits for more than one proof. But for a moment after the signal,
//! the group [is still the same](Certain) without a proof, because no ID is given out again so soon. So
//! Nook looks then at whatever else is in it, and that proves the group from then on.
//!
//! **Gone.** Another process has the ID of the leader, for the same reason, or no process is left.
//! Nothing of the step runs, and what has the ID now is nobody's business.
//!
//! **Not known.** The leader has ended, or nobody knows when it started, and nothing else tells. What
//! runs goes on, and is recorded as left running, for a person to see. Its processes are
//! recorded without the time of their start, as an older version of Nook did it. So nothing takes them
//! for those of the task, no later daemon either, and the temporary files stay until the computer
//! starts again, see [`RecordedLeft`](crate::left::recorded).
//!
//! If the system did not answer in time, that is none of the three, and the same daemon [asks
//! again](super::unsaid).

#[cfg(test)]
pub(super) mod tests;

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::time::Duration;

use rustix::process::Signal;
use tokio::time::{Instant, sleep};

use super::event::Leader;
use crate::Error;
use crate::error::describe;
use crate::event::{LeftProcess, ProcessesLeft};
use crate::left::group::{
    HOLDS, Members, Patience, Proof, Recorded, members_now, members_of, others_now,
};
use crate::left::stop::{Owner, is_same};
use crate::start_time::ToStop;
use crate::store::EventStore;
use crate::supervisor::{ProcessGroup, wait_until_gone};
use crate::task::TaskId;
use crate::task_dir::Whose;
use crate::task_log::Step;

/// How long is waited before the next look, after SIGKILL or after one that failed. On macOS, SIGKILL
/// can miss a process that is being forked at that moment.
const PAUSE: Duration = Duration::from_millis(10);

/// How long [`look_at`] tries to find out what runs. Only a task waits for that, and no client.
const TO_LOOK: Duration = Duration::from_secs(5);

/// How long one look [at the others](look_at_others) may take. If it fails, the next one still has to end
/// while the group is [certain](Certain).
const TO_LOOK_AT_OTHERS: Duration = Duration::from_secs(2);

/// How long is waited between two looks at the others, while the groups have time to end.
const BETWEEN: Duration = Duration::from_millis(500);

/// A moment at which the group was that of the step without a doubt: right before a signal, or when it was
/// looked at so soon after such a moment that nobody else can have got its ID.
///
/// Until it is [`HOLDS`] ago, no ID that was in use then is given out again. So the group is still the
/// same, whatever has ended in it, and so is each process that was in it.
#[derive(Debug, Clone)]
struct Certain {
    at: Instant,
    /// The IDs of what was in it.
    ids: Vec<u32>,
}

/// A process group that may be that of `step`.
#[derive(Debug, Clone)]
pub(super) struct Group {
    /// `None` for the program of a [lead](super::lead), which is no task.
    task: Option<TaskId>,
    step: Step,
    orphan: ProcessGroup,
    /// Whose environment proves it, and the leader that does.
    owner: Owner,
    /// The other thing that proves it, see [`Leader::mark`].
    mark: Option<String>,
    /// What the last look that worked has proved. It stays Proven if the system said nothing of a process
    /// that can prove it again.
    proof: Proof,
    /// What was in it when it was proven, each with its start. While one of them is in the group, it is
    /// still the same. Empty unless `proof` is Proven. What may run is [`left`](Self::left), which can
    /// have others.
    proven: Vec<LeftProcess>,
    /// The last such moment. `None` until it gets a signal.
    certain: Option<Certain>,
    /// How often somebody has looked at each of its processes, see [`Recorded::asked`].
    asked: BTreeMap<u32, u32>,
    /// What the last look has proved, whether it worked or not. A signal follows only from this. It is
    /// of this group alone, so one that nobody can say anything of holds up no other one.
    now: Proof,
    /// Whether the last list has none of its processes, although the system says that there is one.
    is_missed: bool,
    /// Whether it got SIGTERM. Nothing gets SIGKILL before.
    is_told: bool,
    /// What may still run of it, once somebody has looked. Empty if nobody can say what. `None` if
    /// it is gone.
    left: Option<Vec<LeftProcess>>,
    /// Whether everything was asked and answered that can prove it, and nothing did. Then nobody says
    /// more of it later. Not so while it is proven, because it has to end then.
    is_said: bool,
}

impl Group {
    /// The group of `leader`, which was recorded for the `step` of `task`. Its processes work for
    /// `whose` in `worktree`. `None` if no group can have the ID.
    pub(super) fn new(
        (task, step): (impl Into<Option<TaskId>>, Step),
        leader: Leader,
        whose: Whose,
        worktree: &Path,
    ) -> Option<Self> {
        let mark = leader.mark;
        let leader = LeftProcess {
            pid: leader.pgid,
            command: String::new(),
            started: leader.started,
        };
        Some(Self {
            task: task.into(),
            step,
            orphan: ProcessGroup::orphan(leader.pid)?,
            owner: Owner::new(whose, worktree, worktree, vec![leader]),
            mark,
            proof: Proof::Unknown,
            proven: Vec::new(),
            certain: None,
            asked: BTreeMap::new(),
            now: Proof::Unknown,
            is_missed: false,
            is_told: false,
            left: None,
            is_said: false,
        })
    }

    /// Whether this is a group of the active `task`.
    pub(super) fn is_of(&self, task: TaskId) -> bool {
        self.task == Some(task)
    }

    /// Whether something of it may still run. For after a look.
    pub(super) fn may_run(&self) -> bool {
        self.left.is_some()
    }

    /// Whether another look can say more of what is left, or stop it. For after a look.
    pub(super) fn is_open(&self) -> bool {
        self.may_run() && !self.is_said
    }

    /// Whether it can be told from a later group with its ID, however much has started since. If nobody
    /// knows when its leader started, the environment of the task is also that of its next step.
    pub(super) fn is_unmistakable(&self) -> bool {
        self.owner.knows_starts()
    }

    /// That a process of `task` may still run, if this is a group of it and one may.
    pub(super) fn still_runs(&self, task: impl Into<Option<TaskId>>) -> Option<String> {
        let may_run = self.task == task.into() && self.left.is_some();
        may_run.then(|| format!("its process group {} may still run", self.orphan.id()))
    }

    /// Notes that this is the group of the step now, with what the last look found in it.
    fn note_certain(&mut self) {
        let ids = self.left.iter().flatten().map(|process| process.pid);
        self.certain = Some(Certain {
            at: Instant::now(),
            ids: ids.collect(),
        });
    }

    /// What was there when this was the group of the step, if it cannot have become another one since.
    fn still_certain(&self) -> Option<&Certain> {
        let certain = self.certain.as_ref();
        certain.filter(|certain| certain.at.elapsed() < HOLDS)
    }

    /// Whether one of the `found` processes was there when this was the group of the step, and still has to
    /// be the same one, although the system does not say when it started.
    fn has_a_silent_one_that_was_there(&self, found: &Members) -> bool {
        let was_there = |id| {
            let certain = self.still_certain();
            certain.is_some_and(|certain| certain.ids.contains(&id))
        };
        let mut silent = found.processes.iter().filter(|it| it.started.is_none());
        silent.any(|process| was_there(process.pid))
    }

    /// Whether it got SIGTERM and may still run.
    fn has_to_end(&self) -> bool {
        self.is_told && self.left.is_some()
    }

    /// Takes in what the answer that `found` processes in it says about the proof.
    ///
    /// Only an answer that proves the group adds to [`proven`](Self::proven). One that does not can be about
    /// another group that has the ID by now. It leaves the proof as it was if the system said nothing of a
    /// process that can give it again, and takes it away if not.
    fn heed_proof(&mut self, found: &Members) {
        let is_silent = |known: &LeftProcess| {
            let mut found = found.processes.iter();
            found.any(|it| it.pid == known.pid && it.started.is_none())
        };
        if found.proof == Proof::Proven {
            self.proven.retain(is_silent);
            let said = { found.processes.iter() }.filter(|it| it.started.is_some());
            self.proven.extend(said.cloned());
        } else if !self.proven.iter().any(is_silent) {
            self.proven.clear();
        } else {
            return;
        }
        self.proof = found.proof;
    }

    /// The `processes` that were found, each of which the system said nothing this time as it was known
    /// before. Another one can have its ID by now, so that says nothing about the proof.
    fn with_what_was_known(&self, mut processes: Vec<LeftProcess>) -> Vec<LeftProcess> {
        for process in processes.iter_mut().filter(|it| it.started.is_none()) {
            let mut known = self.proven.iter().chain(self.left.iter().flatten());
            if let Some(known) = known.find(|known| known.pid == process.pid) {
                *process = known.clone();
            }
        }
        processes
    }

    /// Nothing of the group is left.
    fn is_over(&mut self) {
        (self.proof, self.left) = (Proof::Gone, None);
        self.proven.clear();
    }

    /// Whether nothing is left of it, as far as that can be said without a list. Only lists show the other
    /// groups of the session that an agent on a terminal had.
    fn has_ended_for_certain(&self) -> bool {
        self.orphan.is_gone() && !matches!(self.step, Step::Agent)
    }

    /// Drops what has ended for certain, without a list of the processes. The proof stays, and so do
    /// the processes whose IDs are still there.
    fn forget_what_ended(&mut self) {
        if self.proof == Proof::Gone {
            return;
        }
        let mut known = self.left.take().unwrap_or_default();
        known.retain(|process| self.orphan.reaches(process.pid.cast_signed()));
        let may_run = !known.is_empty() || !self.has_ended_for_certain();
        self.left = may_run.then_some(known);
    }

    /// Records in `store` what may still run of the group, if something may.
    ///
    /// Only what an answer that proved the group had in it is recorded with its start, by which a later
    /// daemon takes it for the task. If the system said nothing of such a process since, another one can
    /// have its ID. That one has another start, so nobody takes it for this one.
    ///
    /// # Errors
    ///
    /// Fails if the store does.
    pub(super) fn record(&self, store: &mut EventStore) -> Result<(), Error> {
        let pgid = self.orphan.id();
        let (Some(task), Some(mut processes)) = (self.task, self.left.clone()) else {
            return Ok(());
        };
        let is_proven = self.proof == Proof::Proven;
        for process in &mut processes {
            if !self.proven.iter().any(|proven| is_same(proven, process)) {
                process.started = None;
            }
        }
        let step = self.step.id();
        tracing::warn!(%task, step, pgid, is_proven, ?processes, "a step of an earlier daemon may still run");
        store.record_processes_left(task, ProcessesLeft { step, processes })
    }

    /// Like [`record`](Self::record), for a daemon that starts, which does not try it again.
    pub(super) fn record_once(&self, store: &mut EventStore) {
        if let Err(error) = self.record(store) {
            let (pgid, error) = (self.orphan.id(), describe(&error));
            tracing::error!(pgid, error, "could not record that a step may still run");
        }
    }
}

/// Stops those of `groups` that are proven, all at once, and finds out what may still run of each. If
/// `knows_boot` is false, nothing is stopped. Each part of it ends in its share of the `time`.
pub(super) async fn stop(groups: Vec<&mut Group>, knows_boot: bool, time: ToStop) {
    stop_with(
        members_of,
        members_now,
        others_now,
        groups,
        knows_boot,
        time,
    )
    .await;
}

/// Finds out what may still run of each of `groups`, and stops nothing. What the system does not say in
/// [`TO_LOOK`] may still run.
pub(super) async fn look_at(mut groups: Vec<&mut Group>) {
    let end = Instant::now() + TO_LOOK;
    look_until(end, end, members_of, &mut groups).await;
}

/// Does what [`stop`] says, with these ways to find out what runs.
///
/// To `ask` can take seconds, in which a group can end and its ID be given out again. So what it proved
/// only counts for a signal if a `list` that is made right before that proves it again. If there is no
/// list, there is no signal, and it is tried again as long as there is time.
///
/// Nobody needs to `ask` for a group that a list proves, so that never delays its SIGKILL.
///
/// After a signal, it is found out what `others` are in the groups that got it, see [`look_at_others`].
/// That is never before the first signal of any group.
pub(super) async fn stop_with(
    ask: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    list: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    others: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    mut groups: Vec<&mut Group>,
    knows_boot: bool,
    time: ToStop,
) {
    prove_until(time.ask, &ask, &mut groups).await;
    if !knows_boot {
        return;
    }
    // It is better to stop them with less time to end than not at all, or with none. What is left
    // after that is for SIGKILL.
    let latest = time.kill + time.end.saturating_duration_since(time.kill) / 2;
    loop {
        let proven: Vec<_> = groups.iter().map(|it| it.proof == Proof::Proven).collect();
        if !proven.contains(&true) {
            return;
        }
        // As in `prove_until`, those that a list proves do not wait for the others for long.
        if !look_until(time.kill, time.ask, &list, &mut groups).await {
            look_until(latest, time.ask, &list, &mut groups).await;
        }
        // What proved it can have ended since, and left others of the step, which a list may not show.
        let is_lost = { groups.iter().zip(proven) }
            .any(|(it, was_proven)| was_proven && it.proof == Proof::Unknown);
        let is_one_proven = groups.iter().any(|it| it.proof == Proof::Proven);
        let end = if is_one_proven { time.ask } else { latest };
        if !is_lost || Instant::now() >= end {
            break;
        }
        sleep(PAUSE).await;
        look_until(end, end, &ask, &mut groups).await;
    }
    let mut told = Vec::new();
    for it in &mut groups {
        if it.now == Proof::Proven {
            it.note_certain();
            it.orphan.send(Signal::TERM);
            it.is_told = true;
            told.push(it.orphan.clone());
        }
    }
    if told.is_empty() {
        return;
    }
    let pgids: Vec<_> = told.iter().map(ProcessGroup::id).collect();
    tracing::info!(?pgids, "stopping the process groups of an earlier daemon");
    // If SIGTERM came late, the first look at the others may use some of the time for SIGKILL. Without it,
    // there may be nothing that proves the group for that one.
    let now = Instant::now();
    let half = now + time.end.saturating_duration_since(now) / 2;
    let mut until = time.kill.max(half);
    let mut is_looked;
    loop {
        is_looked = look_at_others(&others, &mut groups, until).await;
        until = time.kill;
        let grace = time.kill.saturating_duration_since(Instant::now());
        wait_until_gone(&mut told, grace.min(BETWEEN)).await;
        if told.is_empty() || Instant::now() >= time.kill {
            break;
        }
    }
    let patience = Patience::until(time.end);
    look(&list, &mut groups, &patience).await;
    loop {
        let is_killed = kill_proven(&mut groups);
        if told_of(&groups).next().is_none() {
            break;
        }
        if Instant::now() >= time.end {
            tracing::error!("could not stop all process groups of an earlier daemon");
            break;
        }
        sleep(PAUSE).await;
        // One that was being forked can have missed SIGKILL, and all that could prove it have ended.
        if is_killed || !is_looked {
            is_looked = look_at_others(&others, &mut groups, time.end).await;
        }
        // What was known of a group can have ended, and what it started since is still of the step.
        let is_unproven = told_of(&groups).any(|it| it.proof != Proof::Proven);
        let is_said = is_unproven && look(&ask, &mut groups, &patience).await;
        // Only this knows every proof. What a list does not prove can be proven by the next question, or by
        // the next look at the others if the last one failed.
        if is_said && is_looked && told_of(&groups).all(|it| it.proof != Proof::Proven) {
            break;
        }
        look(&list, &mut groups, &patience).await;
    }
}

/// Those of `groups` that got SIGTERM and may still run.
fn told_of<'a>(groups: &'a [&mut Group]) -> impl Iterator<Item = &'a Group> {
    let groups = groups.iter().map(|it| &**it);
    groups.filter(|it| it.has_to_end())
}

/// Sends SIGKILL to those of `groups` that got SIGTERM and are proven, right after the list that says
/// so. Writing to the log can take long, so that comes after it. Returns whether there is one.
fn kill_proven(groups: &mut [&mut Group]) -> bool {
    let mut pgids = Vec::new();
    for it in groups {
        if it.has_to_end() && it.now == Proof::Proven {
            it.note_certain();
            let ids = it.left.iter().flatten().map(|process| process.pid);
            it.orphan.kill_groups_of(ids);
            pgids.push(it.orphan.id());
        }
    }
    let is_killed = !pgids.is_empty();
    if is_killed {
        tracing::warn!(?pgids, "process groups ignored SIGTERM; sent SIGKILL");
    }
    is_killed
}

/// Lets `ask` find out what is in those of `groups` that got a signal, and adds it to what proves them, but
/// not after `end`.
///
/// It is enough that the group [is certain](Certain) from the signal, or from the last of these looks. The
/// signal can have ended whatever proved it before. If nobody can say what is in it, nothing changes, and
/// this returns false: it is to be tried again. Of one that is not certain anymore, this can say nothing.
async fn look_at_others(
    ask: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    groups: &mut [&mut Group],
    end: Instant,
) -> bool {
    let told = groups.iter_mut().map(|it| &mut **it);
    let mut told: Vec<&mut Group> = told
        .filter(|it| it.has_to_end() && it.still_certain().is_some())
        .collect();
    if told.is_empty() {
        return true;
    }
    let patience = Patience::until(end.min(Instant::now() + TO_LOOK_AT_OTHERS));
    let mut found = match ask(&recorded(&told), &patience).await {
        Ok(found) => found,
        Err(error) => {
            tracing::warn!(%error, "could not list what is left after a signal");
            return false;
        }
    };
    for (it, found) in told.iter().zip(&mut found) {
        if found.proof == Proof::Unknown && it.still_certain().is_some() {
            found.proof = Proof::Proven;
        }
    }
    take(&mut told, Ok(found));
    for it in told {
        if it.now == Proof::Proven {
            it.note_certain();
        }
    }
    true
}

/// Lets `ask` find out which of `groups` are proven, again and again until that is known of all, but
/// not after `end`.
///
/// Those that are proven wait for their SIGTERM meanwhile, and what they wait is missing when they
/// end. So once there is one, nothing is asked again after half of the time.
async fn prove_until(
    end: Instant,
    ask: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    groups: &mut [&mut Group],
) {
    let patience = Patience::until(end);
    let now = Instant::now();
    let half = now + end.saturating_duration_since(now) / 2;
    while !look(&ask, groups, &patience).await {
        let is_one_proven = groups.iter().any(|it| it.proof == Proof::Proven);
        if Instant::now() >= if is_one_proven { half } else { end } {
            return;
        }
        sleep(PAUSE).await;
    }
}

/// Does what [`look`] says until that works, but not after `end`, and after `soon` only until one of
/// `groups` can get a signal. Returns whether one of the two came before the `end`.
async fn look_until(
    end: Instant,
    soon: Instant,
    ask: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    groups: &mut [&mut Group],
) -> bool {
    let patience = Patience::until(end);
    while !look(&ask, groups, &patience).await {
        let is_one_proven = groups.iter().any(|it| it.now == Proof::Proven);
        if is_one_proven && Instant::now() >= soon {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        sleep(PAUSE).await;
    }
    true
}

/// Lets `ask` find out what runs of `groups` now, and which of them are proven. Returns whether it
/// could say all of them. A proof of one holds for a signal also if not.
async fn look(
    ask: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    groups: &mut [&mut Group],
    patience: &Patience,
) -> bool {
    if groups.is_empty() {
        return true;
    }
    let found = ask(&recorded(groups), patience).await;
    take(groups, found)
}

/// What there is to ask about each of `groups`.
fn recorded<'a>(groups: &'a [&mut Group]) -> Vec<Recorded<'a>> {
    let recorded = groups.iter().map(|it| Recorded {
        group: &it.orphan,
        owner: &it.owner,
        mark: it.mark.as_deref(),
        proven: &it.proven,
        asked: &it.asked,
    });
    recorded.collect()
}

/// Takes in what was `found` of `groups`, in their order. Returns whether that is known of all.
///
/// Of one of which it is not, everything that was known before stays, except what has ended for certain.
///
/// A group of which nothing runs is gone. One that is gone never comes back, whatever is found of what
/// has its ID.
fn take(groups: &mut [&mut Group], found: io::Result<Vec<Members>>) -> bool {
    let found = match found {
        Ok(found) => found,
        Err(error) => {
            tracing::warn!(%error, "could not list the processes of an earlier daemon");
            for it in groups {
                it.now = Proof::Unknown;
                it.forget_what_ended();
            }
            return false;
        }
    };
    let mut is_known = true;
    for (it, mut found) in groups.iter_mut().zip(found) {
        it.now = Proof::Unknown;
        for id in &found.asked {
            *it.asked.entry(*id).or_default() += 1;
        }
        if found.proof == Proof::Unknown && it.has_a_silent_one_that_was_there(&found) {
            found.proof = Proof::Proven;
        }
        if [it.proof, found.proof].contains(&Proof::Gone) {
            it.is_over();
        } else if !found.processes.is_empty() {
            it.now = found.proof;
            it.heed_proof(&found);
            // The next answer can prove it again with a start that is only missing in this one.
            let waits = it.proof != found.proof;
            // A list says less than all, so it changes nothing about that, unless it proves the group.
            it.is_said = it.proof != Proof::Proven && (it.is_said || found.is_all_said);
            it.left = Some(it.with_what_was_known(found.processes));
            it.is_missed = false;
            if found.is_unsaid || waits {
                is_known = false;
            }
        } else if !found.is_unsaid && (it.is_missed || it.has_ended_for_certain()) {
            it.is_over();
        } else {
            // Either what is there has exited and nobody has asked for its end, or it started after the
            // list was made, and what started it has ended. Only the latter is in the next list. The first
            // list can also have one that was gone before anybody could ask for its session. If one
            // was in this list and ended before anybody looked at it, the next one can miss it too.
            it.is_missed = !found.is_unsaid;
            it.forget_what_ended();
            is_known = false;
        }
    }
    is_known
}
