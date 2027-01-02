//! A record says only which ID a group had. The group can have ended since, and its ID can be that
//! of another one by then, such as a shell of a person that works in the worktree. So there are
//! three answers, see [`Proof`].
//!
//! **Proven.** The group is stopped. No other group gets the ID while a process of the first one is
//! left in it or in the session of its leader, so one process proves the others:
//!
//! - The process that leads it is the one that nook started, which its ID and the time of its start
//!   tell ([`ProcessGroupStarted::leader_started`](nook_protocol::event::ProcessGroupStarted)).
//! - Or a process of it has the environment of the task.
//! - Or a process of it has the file open that everything inherits from the step
//!   ([`ProcessGroupStarted::mark`](nook_protocol::event::ProcessGroupStarted)). An agent on a
//!   terminal gets a hangup when the daemon dies, so often only its jobs are left.
//!
//! Each signal comes right after a list of the processes that proves the group again. If the
//! processes cannot be listed, nothing gets a signal.
//!
//! A signal can end what proved the group, and leave a process that ignores it. But for a moment
//! after the signal, the group [is certain](Group::is_certain), because no ID is given out again so
//! soon. Whatever is in it then proves it.
//!
//! **Gone.** Another process has the ID of the leader, or no process is left.
//!
//! **Not known.** What runs goes on, and is recorded as left running, for a person to see, without
//! the time of its start. So no later daemon takes it for that of the task, and the temporary files
//! stay until the computer starts again, see [`RecordedLeft`](crate::records::task_left::recorded).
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
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::records::task_log::Step;
use crate::system::boot::boot_id;
use crate::system::error::describe;
use crate::system::left::group::{
    HOLDS, Members, Patience, Proof, Recorded, members_now, members_of, others_now,
};
use crate::system::left::stop::{Owner, is_same};
use crate::system::start_time::{StartTime, ToStop};
use crate::system::supervisor::{ProcessGroup, wait_until_gone};
use nook_protocol::event::{LeftProcess, ProcessGroupStarted, ProcessesLeft};

/// How long to wait before the next look. On macOS, SIGKILL can miss a process that is being forked
/// at that moment.
const PAUSE: Duration = Duration::from_millis(10);

/// Only a task waits for [`look_at`], and no client.
const TO_LOOK: Duration = Duration::from_secs(5);

/// One look [at the others](look_at_others) has to end while the groups are
/// [certain](Group::is_certain), or its answer proves nothing. What hangs is asked again [after
/// half](Patience::wait) of it.
const TO_LOOK_AT_OTHERS: Duration = Duration::from_secs(4);

const BETWEEN: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub(super) struct Group {
    /// `None` for a [lead](super::lead).
    task: Option<TaskId>,
    step: Step,
    orphan: ProcessGroup,
    /// Whose environment and leader prove it.
    owner: Owner,
    mark: Option<String>,
    /// What was proved. It stays Proven if the system said nothing of a process that can prove it
    /// again.
    proof: Proof,
    /// While one of these is in the group, it is still the same. Empty unless `proof` is Proven.
    /// What may run is [`left`](Self::left), which can have others.
    proven: Vec<LeftProcess>,
    /// When this was last the group of the step without a doubt, see
    /// [`is_certain`](Self::is_certain). `None` until it gets a signal.
    certain: Option<Instant>,
    asked: BTreeMap<u32, u32>,
    /// What the last look has proved, whether it worked or not. A signal follows only from this.
    now: Proof,
    /// The last list has none of its processes, although the system says that there is one.
    is_missed: bool,
    /// By SIGTERM. Nothing gets SIGKILL before.
    is_told: bool,
    /// What may still run of it. Empty if nobody can say what, and `None` if it is gone.
    left: Option<Vec<LeftProcess>>,
    /// Whether everything was asked and answered that can prove it, and nothing did.
    is_said: bool,
}

impl Group {
    /// `None` if no group can have the ID.
    pub(super) fn new(
        (task, step): (impl Into<Option<TaskId>>, Step),
        leader: Leader,
        worktree: &Path,
    ) -> Option<Self> {
        let task = task.into();
        let mark = leader.mark;
        let leader = LeftProcess {
            pid: leader.pgid,
            command: String::new(),
            started: leader.started,
        };
        Some(Self {
            task,
            step,
            orphan: ProcessGroup::orphan(leader.pid)?,
            owner: Owner::new(task, worktree, worktree, vec![leader]),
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

    pub(super) fn is_of(&self, task: TaskId) -> bool {
        self.task == Some(task)
    }

    pub(super) fn may_run(&self) -> bool {
        self.left.is_some()
    }

    /// Whether another look can say more, or stop it.
    pub(super) fn is_open(&self) -> bool {
        self.may_run() && !self.is_said
    }

    /// Whether no later group can be taken for it, however much has started since. If nobody knows
    /// when its leader started, the environment of the task is also that of its next step.
    pub(super) fn is_unmistakable(&self) -> bool {
        self.owner.knows_starts()
    }

    pub(super) fn still_runs(&self, task: impl Into<Option<TaskId>>) -> Option<String> {
        let may_run = self.task == task.into() && self.left.is_some();
        may_run.then(|| format!("its process group {} may still run", self.orphan.id()))
    }

    /// Its ID was in use at the last [certain](Self::certain) moment, and is not given out again
    /// until that is [`HOLDS`] ago.
    fn is_certain(&self, then: Instant) -> bool {
        let certain = self.certain;
        certain.is_some_and(|at| then.saturating_duration_since(at) < HOLDS)
    }

    /// Whether what is in it now still proves it, which is over soon after its SIGTERM.
    pub(super) fn cannot_wait(&self) -> bool {
        self.has_to_end() && self.is_certain(Instant::now())
    }

    fn has_to_end(&self) -> bool {
        self.is_told && self.left.is_some()
    }

    /// Only an answer that proves the group adds to [`proven`](Self::proven). One that does not can
    /// be about another group that has the ID by now. It leaves the proof as it was only if the
    /// system said nothing of a process that can give it again.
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

    /// A process of which the system said nothing this time is as it was known before. Another one
    /// can have its ID by now, so that says nothing about the proof.
    fn with_what_was_known(&self, mut processes: Vec<LeftProcess>) -> Vec<LeftProcess> {
        for process in processes.iter_mut().filter(|it| it.started.is_none()) {
            let mut known = self.proven.iter().chain(self.left.iter().flatten());
            if let Some(known) = known.find(|known| known.pid == process.pid) {
                *process = known.clone();
            }
        }
        processes
    }

    fn is_over(&mut self) {
        (self.proof, self.left) = (Proof::Gone, None);
        self.proven.clear();
    }

    /// Only lists show the other groups of the session that an agent on a terminal had.
    fn has_ended_for_certain(&self) -> bool {
        self.orphan.is_gone() && !matches!(self.step, Step::Agent)
    }

    /// Drops only what has ended for certain: the proof stays, and so do the processes whose IDs
    /// are still there.
    fn forget_what_ended(&mut self) {
        if self.proof == Proof::Gone {
            return;
        }
        let mut known = self.left.take().unwrap_or_default();
        known.retain(|process| self.orphan.reaches(process.pid.cast_signed()));
        let may_run = !known.is_empty() || !self.has_ended_for_certain();
        self.left = may_run.then_some(known);
    }

    /// Only what an answer that proved the group had in it is recorded with its start, by which a
    /// later daemon takes it for the task.
    pub(super) fn record(&self, store: &mut EventStore) -> Result<(), Error> {
        let pgid = self.orphan.id();
        let (Some(task), Some(mut processes)) = (self.task, self.left.clone()) else {
            return Ok(());
        };
        for process in &mut processes {
            if !self.proven.iter().any(|proven| is_same(proven, process)) {
                process.started = None;
            }
        }
        let step = self.step.id();
        tracing::warn!(%task, step, pgid, ?processes, "a step of an earlier daemon may still run");
        store.record_processes_left(task, ProcessesLeft { step, processes })
    }

    /// [`record`](Self::record) for a daemon that starts, which does not try it again.
    pub(super) fn record_once(&self, store: &mut EventStore) {
        if let Err(error) = self.record(store) {
            let (pgid, error) = (self.orphan.id(), describe(&error));
            tracing::error!(pgid, error, "could not record that a step may still run");
        }
    }
}

/// That of a program which belongs to no task. `None` if it was in another `boot`.
///
/// Its environment proves nothing, because it is that of the person. No process has the directory
/// `dir` in its own.
pub(super) fn of_nobody(
    ran: &ProcessGroupStarted,
    dir: &Path,
    boot: Option<&str>,
) -> Option<Group> {
    let here = Some(ran).filter(|it| boot.is_none_or(|boot| boot == it.boot_id))?;
    Group::new((None, Step::Agent), here.leader(), dir)
}

/// Stops only what is proven to be the program that `ran`, see [`of_nobody`]. Returns what may
/// still run after that.
pub(crate) async fn stop_of_nobody(ran: &ProcessGroupStarted, dir: &Path) -> Option<String> {
    let boot = boot_id().ok();
    let mut left = of_nobody(ran, dir, boot.as_deref());
    let time = StartTime::begin().to_stop();
    stop(left.iter_mut().collect(), boot.is_some(), time).await;
    left?.still_runs(None)
}

/// Stops all groups that are proven at once. If `knows_boot` is false, nothing is stopped.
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

/// Stops nothing. What the system does not say in [`TO_LOOK`] may still run.
///
/// Of an agent, only the second empty list says that nothing runs. It comes without a pause: in a
/// test whose clock stands still, a pause would never end here, for a blocking thread waits for it.
pub(super) async fn look_at(mut groups: Vec<&mut Group>) {
    let end = Instant::now() + TO_LOOK;
    if !look(members_of, &mut groups, &Patience::until(end)).await {
        look_until(end, end, members_of, &mut groups).await;
    }
}

/// To `ask` can take seconds, in which a group can end and its ID be given out again. So what it
/// proved only counts for a signal if a `list` that is made right before that proves it again. If
/// there is no list, there is no signal, and it is tried again as long as there is time.
///
/// While the groups that got SIGTERM have time to end, it is found out what `others` are in them,
/// see [`look_at_others`]. That is never before the first signal of any group, and SIGKILL never
/// waits for it.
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
    // It is better to stop the groups with less time to end than not at all.
    let latest = time.kill + time.end.saturating_duration_since(time.kill) / 2;
    loop {
        let proven: Vec<_> = groups.iter().map(|it| it.proof == Proof::Proven).collect();
        if !proven.contains(&true) {
            return;
        }
        // The groups that a list proves do not wait for the others for long.
        if !look_until(time.kill, time.ask, &list, &mut groups).await {
            look_until(latest, time.ask, &list, &mut groups).await;
        }
        // What proved a group can have ended, and left others of the step.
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
            it.certain = Some(Instant::now());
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
    // If SIGTERM came late, all of the time is for the list that SIGKILL needs.
    while !told.is_empty() && Instant::now() < time.kill {
        look_at_others(&others, &mut groups, time.kill).await;
        let grace = time.kill.saturating_duration_since(Instant::now());
        wait_until_gone(&mut told, grace.min(BETWEEN)).await;
    }
    let patience = Patience::until(time.end);
    look(&list, &mut groups, &patience).await;
    loop {
        kill_proven(&mut groups);
        if told_of(&groups).next().is_none() {
            break;
        }
        if Instant::now() >= time.end {
            tracing::error!("could not stop all process groups of an earlier daemon");
            break;
        }
        sleep(PAUSE).await;
        // What was known of a group can have ended, and what it started since is still of the step.
        let is_unproven = told_of(&groups).any(|it| it.proof != Proof::Proven);
        let is_said = is_unproven && look(&ask, &mut groups, &patience).await;
        // The next question can prove what a list does not.
        if is_said && told_of(&groups).all(|it| it.proof != Proof::Proven) {
            break;
        }
        look(&list, &mut groups, &patience).await;
    }
}

fn told_of<'a>(groups: &'a [&mut Group]) -> impl Iterator<Item = &'a Group> {
    let groups = groups.iter().map(|it| &**it);
    groups.filter(|it| it.has_to_end())
}

/// Sends SIGKILL right after the list that proves the groups. Writing to the log can take long, so
/// that comes after it. Each [is certain](Group::is_certain) from right before the signal on.
fn kill_proven(groups: &mut [&mut Group]) {
    let mut pgids = Vec::new();
    for it in groups {
        if it.has_to_end() && it.now == Proof::Proven {
            it.certain = Some(Instant::now());
            let ids = it.left.iter().flatten().map(|process| process.pid);
            it.orphan.kill_groups_of(ids);
            pgids.push(it.orphan.id());
        }
    }
    if !pgids.is_empty() {
        tracing::warn!(?pgids, "process groups ignored SIGTERM; sent SIGKILL");
    }
}

/// Asks only about those of `groups` that got SIGTERM. Each answer proves a group that [is
/// certain](Group::is_certain) and keeps it so. Of one that is not certain anymore, this can say
/// nothing.
async fn look_at_others(
    ask: impl AsyncFn(&[Recorded<'_>], &Patience) -> io::Result<Vec<Members>>,
    groups: &mut [&mut Group],
    end: Instant,
) {
    let told = groups.iter_mut().map(|it| &mut **it);
    let mut told: Vec<&mut Group> = told.filter(|it| it.cannot_wait()).collect();
    let patience = Patience::until(end.min(Instant::now() + TO_LOOK_AT_OTHERS));
    look(ask, &mut told, &patience).await;
}

/// Asks until it is known of all `groups` whether they are proven, but not after `end`. Those that
/// are proven wait for their SIGTERM meanwhile. So once there is one, nothing is asked again after
/// half of the time.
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

/// Does what [`look`] says until that works, and after `soon` only until one of `groups` can get a
/// signal. Returns whether one of the two came before the `end`.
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

/// Returns whether `ask` could say everything about all `groups`. A proof of one holds for a signal
/// also if not.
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

/// `found` is in the order of `groups`. Returns whether that is known of all. Of one of which it is
/// not, everything that was known before stays, except what has ended for certain.
///
/// Whatever was seen in a group while that [was certain](Group::is_certain) proves it, and makes it
/// certain once more, from the moment at which it was [seen](Members::seen_at) there.
///
/// A group that is gone never comes back, whatever has its ID.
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
        let is_certain = found.seen_at.is_some_and(|at| it.is_certain(at));
        if found.proof == Proof::Unknown && is_certain {
            found.proof = Proof::Proven;
        }
        if [it.proof, found.proof].contains(&Proof::Gone) {
            it.is_over();
        } else if !found.processes.is_empty() {
            it.now = found.proof;
            if found.proof == Proof::Proven && it.certain.is_some() {
                it.certain = found.seen_at.or(it.certain);
            }
            it.heed_proof(&found);
            // The next answer can prove the group again.
            let waits = it.proof != found.proof;
            // A list says less than all, so it does not change whether everything was said.
            it.is_said = it.proof != Proof::Proven && (it.is_said || found.is_all_said);
            it.left = Some(it.with_what_was_known(found.processes));
            it.is_missed = false;
            if found.is_unsaid || waits {
                is_known = false;
            }
        } else if !found.is_unsaid && (it.is_missed || it.has_ended_for_certain()) {
            it.is_over();
        } else {
            // Either what is there has exited and nobody has asked for its end, or it started after
            // the list was made, and what started it has ended. Only the latter is in the next
            // list. If one ended before anybody looked at it, the next list can miss it too.
            it.is_missed = !found.is_unsaid;
            it.forget_what_ended();
            is_known = false;
        }
    }
    is_known
}
