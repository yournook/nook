//! Whether a process group is still the one that an earlier daemon has started.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::pin::pin;
use std::time::Duration;

use nook_agent::text::cut;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout, timeout_at};

use super::MAX_COMMAND;

#[cfg(target_os = "linux")]
use super::is_held;
use super::looked::{Looked, look};

#[cfg(not(target_os = "linux"))]
use super::macos::{are_held, listed, process_with};
use super::stop::{Owner, Running, is_same};
use super::took::timed;
use crate::system::supervisor::ProcessGroup;
use nook_protocol::event::LeftProcess;

const ASK_LIMIT: usize = 3;

/// On macOS, each look at a process starts a program, and a step can have started hundreds.
const AT_ONCE: usize = 8;

const PAUSE: Duration = Duration::from_millis(200);

/// How old what was said of a process may be when a signal follows from it. No system starts so
/// many processes in that time that an ID is given out again.
pub(crate) const HOLDS: Duration = Duration::from_secs(5);

/// A process that takes longer is there without a word, so that nobody waits for it. This is less
/// than [`HOLDS`], so the next one still gets its turn. On a busy Mac, a look took up to 0.2 s
/// (#665).
const TO_LOOK_AT_ONE: Duration = Duration::from_secs(2);

/// Until when a starting daemon waits for what the system says. Nothing more is proven after that.
///
/// Nobody can tell a question that hangs from one that is slow. So after half of the time that is
/// left, it is asked once more which processes run, beside the first question. `lsof` can hang
/// every time, on a network drive that does not answer, so it gets only half of what is left.
pub(crate) struct Patience {
    end: Instant,
}

impl Patience {
    pub(crate) fn until(end: Instant) -> Self {
        Self { end }
    }

    pub(crate) async fn wait<T, F: Future<Output = io::Result<T>>>(
        &self,
        ask: impl Fn() -> F,
    ) -> io::Result<T> {
        let too_long = || io::Error::other("the system took too long to say what runs");
        let half = self.half().ok_or_else(too_long)?;
        let mut first = pin!(ask());
        if let Ok(answer) = timeout_at(half, &mut first).await {
            return answer;
        }
        let mut second = pin!(ask());
        // If one of them fails, the other one can still answer.
        let either = async {
            tokio::select! {
                answer = &mut first => match answer {
                    Err(_) => second.await,
                    answer => answer,
                },
                answer = &mut second => match answer {
                    Err(_) => first.await,
                    answer => answer,
                },
            }
        };
        { timeout_at(self.end, either).await }.unwrap_or_else(|_| Err(too_long()))
    }

    /// `None` if `ask` takes more than half of the time that is left.
    async fn in_half<T>(&self, ask: impl Future<Output = T>) -> Option<T> {
        timeout_at(self.half()?, ask).await.ok()
    }

    fn half(&self) -> Option<Instant> {
        let now = Instant::now();
        (now < self.end).then(|| now + (self.end - now) / 2)
    }
}

pub(crate) struct Recorded<'a> {
    pub(crate) group: &'a ProcessGroup,
    pub(crate) owner: &'a Owner,
    pub(crate) mark: Option<&'a str>,
    /// What was in the group when it was proven. One of them that is still there proves it again.
    pub(crate) proven: &'a [LeftProcess],
    /// How often somebody has looked at each process, by its ID. If the time is never enough for
    /// all, each gets its turn in one of the looks.
    pub(crate) asked: &'a BTreeMap<u32, u32>,
}

#[derive(Debug, Clone)]
pub(super) struct Asked<'a> {
    pub(super) ids: Vec<u32>,
    pub(super) mark: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Listed {
    pub(super) id: u32,
    pub(super) group: u32,
}

struct Counted {
    id: u32,
    /// By the IDs of the groups. Each has the moment right after the list if the process was still
    /// in it, before anybody looked at one.
    was_in: BTreeMap<u32, Option<Instant>>,
    is_asked: bool,
    /// `None` if the system said nothing or nobody has looked. The process can still run.
    looked: Option<Looked>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LooksFor {
    Proof,
    /// Right before a signal. The start of one process is enough to prove a group.
    Signal,
    /// For the start of each process that did not prove its group before.
    Starts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Proof {
    /// One of its processes provably belongs to the owner.
    Proven,
    /// Another process has the ID of the leader, which the system gives out only once nothing is
    /// left in the group and in the session of the leader.
    Gone,
    #[default]
    Unknown,
}

#[derive(Debug)]
pub(crate) struct Members {
    pub(crate) processes: Vec<LeftProcess>,
    /// When one of them was seen in the group first, right after the list. `None` if each was seen
    /// there only after the looks.
    pub(crate) seen_at: Option<Instant>,
    pub(crate) asked: Vec<u32>,
    pub(crate) proof: Proof,
    /// Whether nobody could say something that can still prove the group, such as who has a file
    /// open. The next answer can be another one.
    pub(crate) is_unsaid: bool,
    /// Whether every question that can prove the group was answered. If that proved nothing,
    /// nothing will.
    pub(crate) is_all_said: bool,
}

impl Default for Members {
    fn default() -> Self {
        Self {
            processes: Vec::new(),
            seen_at: Some(Instant::now()),
            asked: Vec::new(),
            proof: Proof::default(),
            is_unsaid: false,
            is_all_said: false,
        }
    }
}

/// What runs in each of `groups`, or in the session that its leader led, in this order. Uses every
/// proof that there is, so it can take long.
pub(crate) async fn members_of(
    groups: &[Recorded<'_>],
    patience: &Patience,
) -> io::Result<Vec<Members>> {
    let running = in_groups(groups, patience, LooksFor::Proof).await?;
    let (mut all, are_whole): (Vec<_>, Vec<_>) =
        groups.iter().map(|it| it.members(&running)).unzip();
    prove_by_files(groups, &mut all, patience, are_held).await;
    for (it, is_whole) in all.iter_mut().zip(are_whole) {
        it.note_what_was_said(is_whole);
    }
    Ok(all)
}

/// Uses only the proof that the start of a process gives, which is never older than it
/// [holds](HOLDS). So it is still true when a signal is sent right after this.
///
/// A process that is not needed for a proof is there without a start and a command.
pub(crate) async fn members_now(
    groups: &[Recorded<'_>],
    patience: &Patience,
) -> io::Result<Vec<Members>> {
    let running = in_groups(groups, patience, LooksFor::Signal).await?;
    Ok(groups.iter().map(|it| it.members(&running).0).collect())
}

/// Has the start of each process that did not [prove](Recorded::proven) its group before. The
/// others are there without a word, so this is for groups that are still the same because of
/// something else.
pub(crate) async fn others_now(
    groups: &[Recorded<'_>],
    patience: &Patience,
) -> io::Result<Vec<Members>> {
    let running = in_groups(groups, patience, LooksFor::Starts).await?;
    Ok(groups.iter().map(|it| it.members(&running).0).collect())
}

impl Members {
    /// For after everything was asked. `is_whole` is whether all was said of each process in the
    /// group.
    fn note_what_was_said(&mut self, is_whole: bool) {
        self.is_unsaid |= !is_whole && self.proof == Proof::Unknown;
        self.is_all_said = !self.is_unsaid;
    }
}

impl Recorded<'_> {
    /// Also returns whether the system said [all](Looked::is_whole) of each process, and none has
    /// left the group since the list. What one started before it ended is not in the list.
    fn members(&self, few: &[Counted]) -> (Members, bool) {
        let mut members = Members {
            seen_at: None,
            ..Members::default()
        };
        let mut looked = few.iter().filter_map(|it| it.looked.as_ref());
        if looked.any(|it| self.owner.is_after_a_named_one(&it.running.process)) {
            members.proof = Proof::Gone;
            return (members, true);
        }
        let mut are_whole = true;
        for counted in few {
            let Counted {
                id, was_in, looked, ..
            } = counted;
            // Asked only once, or it could be in the group for one answer and not for the other.
            let was_in = was_in.get(&self.group.id());
            if !self.group.reaches(id.cast_signed()) {
                are_whole &= was_in.is_none();
                continue;
            }
            members.seen_at = members.seen_at.or(was_in.copied().flatten());
            members.asked.extend(counted.is_asked.then_some(*id));
            let silent = Looked::silent(*id);
            let Looked { running, is_whole } = looked.as_ref().unwrap_or(&silent);
            if self.is_proven_by(running) {
                members.proof = Proof::Proven;
            }
            let mut process = running.process.clone();
            cut(&mut process.command, MAX_COMMAND);
            members.processes.push(process);
            are_whole &= is_whole;
        }
        // Not an empty group: the next list shows what the one that ended has started.
        members.is_unsaid = members.processes.is_empty() && !are_whole;
        (members, are_whole)
    }

    fn is_proven_by(&self, running: &Running) -> bool {
        let mut proven = self.proven.iter();
        proven.any(|proven| is_same(proven, &running.process)) || self.owner.owns(running)
    }

    /// First those whose start can prove the group: its leader, and what was proven before. The
    /// others can only do it with their environment, so they are left out [for a
    /// signal](LooksFor::Signal). Of each kind, those come first that were [asked](Self::asked)
    /// least often.
    fn to_look_at(&self, few: &[Counted], looks: LooksFor) -> Vec<u32> {
        let leader = self.group.id();
        let place = |it: &Counted| {
            let is_in = it.was_in.contains_key(&leader);
            let is_known = self.proven.iter().any(|proven| proven.pid == it.id);
            match looks {
                LooksFor::Starts => (is_in && !is_known).then_some(0),
                _ if it.id == leader => Some(0),
                _ if !is_in => None,
                _ if is_known => Some(1),
                LooksFor::Proof => Some(2),
                LooksFor::Signal => None,
            }
        };
        let mut ids: Vec<_> = { few.iter() }
            .filter_map(|it| Some((place(it)?, self.asked.get(&it.id), it.id)))
            .collect();
        ids.sort_unstable();
        ids.into_iter().map(|(.., id)| id).collect()
    }
}

/// Proves those of `groups` that have a process with the file of their step open. `ask` is asked
/// for all of them at once. If it cannot say it in time, that is [unsaid](Members::is_unsaid).
async fn prove_by_files<'a, F: Future<Output = Vec<io::Result<bool>>>>(
    groups: &[Recorded<'a>],
    all: &mut [Members],
    patience: &Patience,
    ask: impl Fn(Vec<Asked<'a>>) -> F,
) {
    let mut open: Vec<_> = { groups.iter().zip(all) }
        .filter(|(_, it)| it.proof == Proof::Unknown && !it.processes.is_empty())
        .filter_map(|(group, it)| {
            let ids = it.processes.iter().map(|process| process.pid).collect();
            let mark = group.mark?;
            Some((Asked { ids, mark }, it))
        })
        .collect();
    let ask_for_all = async {
        let mut asked = 0;
        while !open.is_empty() && asked < ASK_LIMIT {
            if asked > 0 {
                // The question can fail for a moment.
                sleep(PAUSE).await;
            }
            asked += 1;
            let answers = ask(open.iter().map(|(asked, _)| asked.clone()).collect());
            let answers = timed("who has the file of a step open", answers).await;
            let mut answers = answers.into_iter();
            open.retain_mut(|(asked, members)| match answers.next() {
                Some(Ok(is_held)) => {
                    if is_held {
                        members.proof = Proof::Proven;
                    }
                    false
                }
                answer => {
                    let error = answer.and_then(Result::err);
                    tracing::warn!(
                        ?asked,
                        ?error,
                        "nobody says whether processes are of a step"
                    );
                    true
                }
            });
        }
    };
    if patience.in_half(ask_for_all).await.is_none() {
        tracing::warn!("it took too long to find out whether processes are of a step");
    }
    for (_, members) in open {
        members.is_unsaid = true;
    }
}

#[cfg(target_os = "linux")]
async fn are_held(asked: Vec<Asked<'_>>) -> Vec<io::Result<bool>> {
    let asked = asked.iter();
    asked.map(|it| is_held(&it.ids, it.mark)).collect()
}

/// `ask` can fail for a moment, such as while too many files are open, and what is decided by it is
/// decided for good. It is not asked again after `end`.
async fn asked_again<T, F: Future<Output = io::Result<T>>>(
    end: Option<Instant>,
    ask: impl Fn() -> F,
) -> io::Result<T> {
    let mut asked = 1;
    loop {
        let answer = ask().await;
        let is_over = end.is_some_and(|end| Instant::now() + PAUSE >= end);
        if answer.is_ok() || asked == ASK_LIMIT || is_over {
            return answer;
        }
        asked += 1;
        sleep(PAUSE).await;
    }
}

async fn in_groups(
    groups: &[Recorded<'_>],
    patience: &Patience,
    looks: LooksFor,
) -> io::Result<Vec<Counted>> {
    let shows = matches!(looks, LooksFor::Proof);
    let list = || timed("which processes run", listed());
    let look = move |id| timed(format!("what process {id} is"), look(id, shows));
    few_in_time(groups, patience, looks, list, look).await
}

/// Fails only if there is no list in time. What the looks did not say by their end is missing in
/// the answer.
///
/// [For any proof](LooksFor::Proof), half of the time that is left after the list stays for the
/// question who has a file open, which can prove a group with hundreds of processes at once.
///
/// The looks go on for no longer than what was seen right after the list [holds](HOLDS), so the
/// group that a process is in after them is still the one in which it was [seen](Members::seen_at).
async fn few_in_time<I, L>(
    groups: &[Recorded<'_>],
    patience: &Patience,
    looks: LooksFor,
    list: impl Fn() -> I,
    look: impl Fn(u32) -> L,
) -> io::Result<Vec<Counted>>
where
    I: Future<Output = io::Result<Vec<Listed>>>,
    L: Future<Output = Option<Looked>> + Send + 'static,
{
    let whole = || async {
        let listed = list().await?;
        // `ps` can fail without a word, but it lists this process if it works.
        if !listed.iter().any(|it| it.id == std::process::id()) {
            return Err(io::Error::other("the list of the processes is not whole"));
        }
        Ok(listed)
    };
    let listed = in_time(patience, whole).await?;
    let now = Instant::now();
    let end = if looks == LooksFor::Proof {
        patience.half().unwrap_or(now)
    } else {
        patience.end
    };
    let until = end.min(now + HOLDS);
    Ok(few(groups, listed, until, looks, look).await)
}

async fn in_time<T, F>(patience: &Patience, ask: impl Fn() -> F) -> io::Result<T>
where
    F: Future<Output = io::Result<T>>,
{
    asked_again(Some(patience.end), || patience.wait(&ask)).await
}

/// The processes that are in one of `groups` or in the session of its leader, and whatever has the
/// ID of the leader now.
///
/// `look` asks only about these, because on macOS, the arguments of all processes take seconds
/// while many programs start. The groups take turns, so that one with hundreds of processes does
/// not keep the others from their proof. A process that was not looked at by `until` is there
/// without a word.
async fn few<L>(
    groups: &[Recorded<'_>],
    listed: Vec<Listed>,
    until: Instant,
    looks: LooksFor,
    look: impl Fn(u32) -> L,
) -> Vec<Counted>
where
    L: Future<Output = Option<Looked>> + Send + 'static,
{
    let now = Instant::now();
    let counts = |Listed { id, group }: Listed| {
        let was_in = groups.iter().filter_map(|it| {
            let (its, is_in) = (it.group.id(), it.group.reaches(id.cast_signed()));
            (is_in || its == group).then_some((its, is_in.then_some(now)))
        });
        let was_in: BTreeMap<_, _> = was_in.collect();
        let leads = groups.iter().any(|it| it.group.id() == id);
        (leads || !was_in.is_empty()).then_some(Counted {
            id,
            was_in,
            is_asked: false,
            looked: None,
        })
    };
    let mut few: Vec<_> = listed.into_iter().filter_map(counts).collect();
    few.sort_unstable_by_key(|it| it.id);
    let mut turns = Vec::new();
    for (number, group) in groups.iter().enumerate() {
        let ids = group.to_look_at(&few, looks).into_iter().enumerate();
        turns.extend(ids.map(|(turn, id)| (turn, id, number)));
    }
    turns.sort_unstable();
    let mut waiting: BTreeSet<usize> = turns.iter().map(|(_, _, number)| *number).collect();
    let mut turns = turns.into_iter();
    let mut begun = JoinSet::new();
    while !waiting.is_empty() {
        while begun.len() < AT_ONCE
            && let Some((_, id, _)) = turns.find(|(_, _, number)| waiting.contains(number))
        {
            for counted in few.iter_mut().filter(|it| it.id == id) {
                counted.is_asked = true;
            }
            let look = timeout(TO_LOOK_AT_ONE, look(id));
            begun.spawn(async move { (id, look.await.ok().flatten()) });
        }
        let Ok(Some(looked)) = timeout_at(until, begun.join_next()).await else {
            break;
        };
        let (id, looked) = looked.expect("looking at a process does not panic");
        let counted = few.iter_mut().find(|it| it.id == id);
        if let (Some(counted), Some(looked)) = (counted, looked) {
            if looks == LooksFor::Signal {
                let is_proven = |group: &Recorded<'_>| {
                    group.is_proven_by(&looked.running) && group.group.reaches(id.cast_signed())
                };
                waiting.retain(|number| !is_proven(&groups[*number]));
            }
            counted.looked = Some(looked);
        }
    }
    few
}

#[cfg(target_os = "linux")]
async fn listed() -> io::Result<Vec<Listed>> {
    use nix::unistd::{Pid, getpgid};

    let list = || -> io::Result<Vec<Listed>> {
        let ids = crate::system::supervisor::process_ids()?.into_iter();
        let listed = ids.map(|id| Listed {
            id: id.cast_unsigned(),
            // The process has ended, and 0 is no group.
            group: getpgid(Some(Pid::from_raw(id)))
                .map_or(0, |group| group.as_raw().cast_unsigned()),
        });
        Ok(listed.collect())
    };
    // A read can hang, and whoever waits has to be able to give up.
    let listed = tokio::task::spawn_blocking(list).await;
    listed.expect("listing the processes does not panic")
}

/// As [`LeftProcess::started`]. `None` if the process has exited or the system does not say. Stays
/// the same when the process becomes another program.
pub(crate) async fn started(id: u32) -> Option<String> {
    started_of(|| process_with(id)).await
}

/// Looks only once, for a caller that may block.
pub(crate) fn started_now(id: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    let process = super::process(id.cast_signed());
    #[cfg(not(target_os = "linux"))]
    let process = super::macos::process_now(id);
    process.and_then(|process| process.started)
}

/// A step that is recorded without its start is never proven by it, so this looks again.
async fn started_of<F: Future<Output = Option<LeftProcess>>>(
    look: impl Fn() -> F,
) -> Option<String> {
    let look = &look;
    let started = || async move {
        let started = look().await.and_then(|process| process.started);
        started.ok_or_else(|| io::Error::other("the process is not listed"))
    };
    asked_again(None, started).await.ok()
}

#[cfg(target_os = "linux")]
fn process_with(id: u32) -> std::future::Ready<Option<LeftProcess>> {
    std::future::ready(super::process(id.cast_signed()))
}

#[cfg(test)]
mod tests;
