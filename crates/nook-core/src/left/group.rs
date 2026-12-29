//! What runs in a process group that an earlier daemon has started, and whether it is still that one.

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
use super::stop::{Owner, is_same};
use super::took::timed;
use crate::event::LeftProcess;
use crate::supervisor::ProcessGroup;

/// How often the system is asked if that fails.
const ASK_LIMIT: usize = 3;

/// At how many processes is looked at the same time. A step can have started hundreds, and on macOS, each
/// look starts a program.
const AT_ONCE: usize = 8;

/// How long it waits before it asks again.
const PAUSE: Duration = Duration::from_millis(200);

/// How old what was said of a process may be when a signal follows from it. A group can end meanwhile,
/// but no system starts so many processes in that time that its ID is given out again.
const HOLDS: Duration = Duration::from_secs(5);

/// How long one process is looked at. One that takes longer is there without a word, so that nobody
/// waits for it to hear of the others. It is less than [`HOLDS`] with the time of a slow list. On a busy
/// Mac, a look took up to 0.2 s, and a list of the IDs less than 1 s (#665).
const TO_LOOK_AT_ONE: Duration = Duration::from_secs(2);

/// Until when a starting daemon waits for what the system says, whatever it is asked. Nothing is asked
/// after that, so nothing more is proven.
///
/// A question can hang, and it can be only slow, as on a Mac on which many programs start. Nobody can
/// tell the two apart. So what is asked about the processes is asked once more after half of the time
/// that is left, and the first question goes on beside the second one: one that hangs is asked again,
/// and the answer to one that is slow is not lost.
///
/// `lsof` is the exception. It can hang every time, on a network drive that does not answer. So it gets
/// half of what is left and no more, and the questions about the processes, which do not depend on one,
/// still get their time then.
pub(crate) struct Patience {
    end: Instant,
}

impl Patience {
    pub(crate) fn until(end: Instant) -> Self {
        Self { end }
    }

    /// The answer of `ask` about the processes, if it comes in time.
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

    /// What `ask` returns, or `None` if it takes more than half of the time that is left. It is not
    /// even begun after the end.
    async fn in_half<T>(&self, ask: impl Future<Output = T>) -> Option<T> {
        timeout_at(self.half()?, ask).await.ok()
    }

    /// When half of the time that is left is over, or `None` after the end.
    fn half(&self) -> Option<Instant> {
        let now = Instant::now();
        (now < self.end).then(|| now + (self.end - now) / 2)
    }
}

/// A process group that was recorded, and what can prove that the one with its ID is still that one.
pub(crate) struct Recorded<'a> {
    pub(crate) group: &'a ProcessGroup,
    /// Whom it belongs to. It names the leader.
    pub(crate) owner: &'a Owner,
    /// What everything has open that its step started, see [`Trace::mark`](super::Trace::mark).
    pub(crate) mark: Option<&'a str>,
    /// What was in the group when it was proven. While one of them is still there, the group is still
    /// the same.
    pub(crate) proven: &'a [LeftProcess],
}

/// The question whether one of the processes `ids` has the file with this `mark` open.
#[derive(Debug, Clone)]
pub(super) struct Asked<'a> {
    pub(super) ids: Vec<u32>,
    pub(super) mark: &'a str,
}

/// A process in the list of all that run.
#[derive(Debug, Clone, Copy)]
pub(super) struct Listed {
    pub(super) id: u32,
    /// The ID of the group that it was in then.
    pub(super) group: u32,
}

/// What was found of the processes that count for the groups that are asked for.
#[derive(Default)]
struct Few {
    looked: Vec<Looked>,
    /// The groups of those that ended between the list and the look at them. What they have started
    /// since is not in the list, so nobody knows whether something is there.
    ended_in: Vec<u32>,
}

/// Whether the group that has a recorded ID now is the one that was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Proof {
    /// It is, because one of its processes provably belongs to the owner.
    Proven,
    /// It is not. Another process has the ID of the leader, which the system gives out only once
    /// nothing is left in the group and in the session of the leader.
    Gone,
    /// Nobody knows.
    #[default]
    Unknown,
}

/// What runs in a process group. Nothing if that is [gone](Proof::Gone).
#[derive(Debug, Default)]
pub(crate) struct Members {
    pub(crate) processes: Vec<LeftProcess>,
    pub(crate) proof: Proof,
    /// Whether nobody could say something that can still prove it, such as who has a file open, or
    /// whether something is left in it at all. The next answer can be another one.
    pub(crate) is_unsaid: bool,
    /// Whether every question was asked that can prove it, and each was answered. If that proved
    /// nothing, nothing will.
    pub(crate) is_all_said: bool,
}

/// What runs now in each of `groups`, or in the session that its leader led, in this order. It
/// uses every proof that there is, so it can take long.
///
/// # Errors
///
/// Fails if the processes cannot be listed.
pub(crate) async fn members_of(
    groups: &[Recorded<'_>],
    patience: &Patience,
) -> io::Result<Vec<Members>> {
    let running = in_groups(groups, patience, true).await?;
    let (mut all, are_whole): (Vec<_>, Vec<_>) =
        groups.iter().map(|it| it.members(&running)).unzip();
    prove_by_files(groups, &mut all, patience, are_held).await;
    for (it, is_whole) in all.iter_mut().zip(are_whole) {
        it.note_what_was_said(is_whole);
    }
    Ok(all)
}

/// Like [`members_of`], but only with the IDs and the starts of the processes, and only if that took
/// no longer than it [holds](HOLDS). So it is still true when a signal is sent right after it.
pub(crate) async fn members_now(
    groups: &[Recorded<'_>],
    patience: &Patience,
) -> io::Result<Vec<Members>> {
    let running = in_groups(groups, patience, false).await?;
    Ok(groups.iter().map(|it| it.members(&running).0).collect())
}

impl Members {
    /// Notes whether all was said that can prove the group, after everything was asked. `is_whole` tells
    /// whether that is so of each process in it.
    fn note_what_was_said(&mut self, is_whole: bool) {
        self.is_unsaid |= !is_whole && self.proof == Proof::Unknown;
        self.is_all_said = !self.is_unsaid;
    }
}

impl Recorded<'_> {
    /// Which of the `few` processes are in the group, and what they prove. Also returns whether the
    /// system said all that was asked of [each](Looked::is_whole), and none has ended meanwhile.
    fn members(&self, few: &Few) -> (Members, bool) {
        let mut members = Members::default();
        if { few.looked.iter() }.any(|it| self.owner.is_after_a_named_one(&it.running.process)) {
            members.proof = Proof::Gone;
            return (members, true);
        }
        let mut are_whole = !few.ended_in.contains(&self.group.id());
        for Looked { running, is_whole } in &few.looked {
            let mut process = running.process.clone();
            if self.group.reaches(process.pid.cast_signed()) {
                let was_there = { self.proven.iter() }.any(|proven| is_same(proven, &process));
                if was_there || self.owner.owns(running) {
                    members.proof = Proof::Proven;
                }
                cut(&mut process.command, MAX_COMMAND);
                members.processes.push(process);
                are_whole &= is_whole;
            }
        }
        // Not an empty group: the next list shows what the one that ended has started.
        members.is_unsaid = members.processes.is_empty() && !are_whole;
        (members, are_whole)
    }
}

/// Proves those of `groups` that are not yet proven in `all` and have a process with the file of
/// their step open. `ask` is asked for all of them at once, and only if there is something to ask. If
/// it cannot say it, or not in time, that is [unsaid](Members::is_unsaid).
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
                // It can fail for a moment, as in `asked_again`.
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

/// The answer to each of `asked`.
#[cfg(target_os = "linux")]
async fn are_held(asked: Vec<Asked<'_>>) -> Vec<io::Result<bool>> {
    let asked = asked.iter();
    asked.map(|it| is_held(&it.ids, it.mark)).collect()
}

/// What `ask` returns. It can fail for a moment, such as while too many files are open, and what is
/// decided by it is decided for good, so it is asked again, but not after `end`.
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

/// The processes that count for one of `groups`, see [`few`], with their environment if it `shows` that.
async fn in_groups(groups: &[Recorded<'_>], patience: &Patience, shows: bool) -> io::Result<Few> {
    let list = || timed("which processes run", listed());
    let look = move |id| timed(format!("what process {id} is"), look(id, shows));
    few_in_time(groups, patience, shows, list, look).await
}

/// Does what [`few`] says as long as there is `patience`. Only an answer that `shows` the environments
/// can be old, because nothing gets a signal right after it.
async fn few_in_time<I, L>(
    groups: &[Recorded<'_>],
    patience: &Patience,
    shows: bool,
    list: impl Fn() -> I,
    look: impl Fn(u32) -> L,
) -> io::Result<Few>
where
    I: Future<Output = io::Result<Vec<Listed>>>,
    L: Future<Output = Option<Looked>> + Send + 'static,
{
    let ask = || while_it_holds(!shows, few(groups, &list, &look));
    in_time(patience, ask).await
}

/// The `answer`, unless a signal `depends` on it and it took longer than it [holds](HOLDS).
async fn while_it_holds<T>(
    depends: bool,
    answer: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    if !depends {
        return answer.await;
    }
    let too_old =
        || io::Error::other("what runs can have changed since the system began to say it");
    { timeout(HOLDS, answer).await }.unwrap_or_else(|_| Err(too_old()))
}

/// What `ask` returns, which is asked again if it fails for a moment, as long as there is `patience`.
async fn in_time<T, F>(patience: &Patience, ask: impl Fn() -> F) -> io::Result<T>
where
    F: Future<Output = io::Result<T>>,
{
    asked_again(Some(patience.end), || patience.wait(&ask)).await
}

/// The processes that count for one of `groups`: those that are in it or in the session of its leader,
/// and whatever has the ID of the leader now.
///
/// `list` says only the ID and the group of all that run. Then `look` asks about each one that counts, and
/// about no other. On macOS, the arguments of all processes are what takes seconds while many programs
/// start, and `ps` reads them for all, also if it is asked about a few at once.
///
/// A process that is in a group and of which the system says nothing is there without its start. It
/// must not be taken for one that has ended, nor keep anybody from an answer about the other groups.
async fn few<I, L>(
    groups: &[Recorded<'_>],
    list: impl Fn() -> I,
    look: impl Fn(u32) -> L,
) -> io::Result<Few>
where
    I: Future<Output = io::Result<Vec<Listed>>>,
    L: Future<Output = Option<Looked>> + Send + 'static,
{
    let listed = list().await?;
    // `ps` can fail without a word, but it lists this process if it works.
    if !listed.iter().any(|it| it.id == std::process::id()) {
        return Err(io::Error::other("the list of the processes is not whole"));
    }
    let is_in_one = |id: u32| { groups.iter() }.any(|it| it.group.reaches(id.cast_signed()));
    // The groups that it was in, and whether anybody has to look at it.
    let counts = |Listed { id, group }: Listed| {
        let was_in =
            |it: &&Recorded<'_>| it.group.id() == group || it.group.reaches(id.cast_signed());
        let was_in: Vec<_> = { groups.iter() }
            .filter(was_in)
            .map(|it| it.group.id())
            .collect();
        let leads = groups.iter().any(|it| it.group.id() == id);
        (leads || !was_in.is_empty()).then_some((id, was_in))
    };
    let mut counting = listed.into_iter().filter_map(counts);
    let mut looks = JoinSet::new();
    let mut few = Few::default();
    loop {
        while looks.len() < AT_ONCE
            && let Some((id, was_in)) = counting.next()
        {
            let look = timeout(TO_LOOK_AT_ONE, look(id));
            looks.spawn(async move { (id, was_in, look.await.ok().flatten()) });
        }
        let Some(looked) = looks.join_next().await else {
            break;
        };
        let (id, was_in, looked) = looked.expect("looking at a process does not panic");
        match looked {
            Some(looked) => few.looked.push(looked),
            None if is_in_one(id) => few.looked.push(Looked::silent(id)),
            None => few.ended_in.extend(was_in),
        }
    }
    few.looked.sort_by_key(|looked| looked.running.process.pid);
    Ok(few)
}

/// All processes.
#[cfg(target_os = "linux")]
async fn listed() -> io::Result<Vec<Listed>> {
    use nix::unistd::{Pid, getpgid};

    let list = || -> io::Result<Vec<Listed>> {
        let ids = crate::supervisor::process_ids()?.into_iter();
        let listed = ids.map(|id| Listed {
            id: id.cast_unsigned(),
            // No group has this ID. It has ended since then.
            group: getpgid(Some(Pid::from_raw(id)))
                .map_or(0, |group| group.as_raw().cast_unsigned()),
        });
        Ok(listed.collect())
    };
    // On a thread of its own, because a read can hang, and whoever waits has to be able to give up.
    let listed = tokio::task::spawn_blocking(list).await;
    listed.expect("listing the processes does not panic")
}

/// When the process `id` started, as [`LeftProcess::started`], or `None` if it has exited or the
/// system does not say. It stays the same when the process becomes another program.
pub(crate) async fn started(id: u32) -> Option<String> {
    started_of(|| process_with(id)).await
}

/// Like [`started`], but looks only once, for a caller that may block.
pub(crate) fn started_now(id: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    let process = super::process(id.cast_signed());
    #[cfg(not(target_os = "linux"))]
    let process = super::macos::process_now(id);
    process.and_then(|process| process.started)
}

/// When the process that `look` returns started. A step that is recorded without its start is never
/// proven by it, so it looks again if it finds none.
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

/// The process `id`, unless it has exited.
#[cfg(target_os = "linux")]
fn process_with(id: u32) -> std::future::Ready<Option<LeftProcess>> {
    std::future::ready(super::process(id.cast_signed()))
}

#[cfg(test)]
mod tests;
