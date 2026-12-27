//! What runs in a process group that an earlier daemon has started, and whether it is still that one.

use std::io;
use std::time::Duration;

use nook_agent::text::cut;
use tokio::time::{Instant, sleep, timeout_at};

use super::MAX_COMMAND;
#[cfg(target_os = "linux")]
use super::is_held;
#[cfg(not(target_os = "linux"))]
use super::macos::{are_held, listed, process_with, running};
use super::stop::{Owner, Running, is_same};
#[cfg(target_os = "linux")]
use super::stop::{running, running as listed};
use crate::event::LeftProcess;
use crate::supervisor::ProcessGroup;

/// How often the system is asked if that fails.
const ASK_LIMIT: usize = 3;

/// How long it waits before it asks again.
const PAUSE: Duration = Duration::from_millis(200);

/// Until when a starting daemon waits for what the system says, whatever it is asked. Nothing is asked
/// after that, so nothing more is proven.
///
/// Each question gets half of what is left, so that one that hangs leaves time to ask again. `lsof`
/// can hang every time, on a network drive that does not answer. The lists of the processes, which do
/// not depend on one, still get their time then.
pub(crate) struct Patience {
    end: Instant,
}

impl Patience {
    pub(crate) fn until(end: Instant) -> Self {
        Self { end }
    }

    /// The answer of `ask` about the processes, if it comes in time.
    pub(crate) async fn wait<T>(&self, ask: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        self.in_time(ask).await.unwrap_or_else(|| {
            Err(io::Error::other(
                "the system took too long to say what runs",
            ))
        })
    }

    /// What `ask` returns, or `None` if it takes too long. It is not even begun after the end.
    async fn in_time<T>(&self, ask: impl Future<Output = T>) -> Option<T> {
        let now = Instant::now();
        if now >= self.end {
            return None;
        }
        timeout_at(now + (self.end - now) / 2, ask).await.ok()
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
    /// Whether only the open files can still prove it, and nobody could say who has them open. The
    /// next answer can be another one.
    pub(crate) is_unsaid: bool,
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
    let running = whole_list(patience, running).await?;
    let mut all: Vec<_> = groups.iter().map(|it| it.members(&running)).collect();
    prove_by_files(groups, &mut all, patience, are_held).await;
    Ok(all)
}

/// Like [`members_of`], but only with what a single list of the processes proves. So it is still
/// true when a signal is sent right after it.
pub(crate) async fn members_now(
    groups: &[Recorded<'_>],
    patience: &Patience,
) -> io::Result<Vec<Members>> {
    let running = whole_list(patience, listed).await?;
    Ok(groups.iter().map(|it| it.members(&running)).collect())
}

impl Recorded<'_> {
    /// Which of the processes that are `running` are in the group, and what they prove.
    fn members(&self, running: &[Running]) -> Members {
        let mut members = Members::default();
        if { running.iter() }.any(|running| self.owner.is_after_a_named_one(&running.process)) {
            members.proof = Proof::Gone;
            return members;
        }
        for running in running {
            let mut process = running.process.clone();
            if self.group.reaches(process.pid.cast_signed()) {
                let was_there = { self.proven.iter() }.any(|proven| is_same(proven, &process));
                if was_there || self.owner.owns(running) {
                    members.proof = Proof::Proven;
                }
                cut(&mut process.command, MAX_COMMAND);
                members.processes.push(process);
            }
        }
        members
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
            let answers = ask(open.iter().map(|(asked, _)| asked.clone()).collect()).await;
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
    if patience.in_time(ask_for_all).await.is_none() {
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

/// What `list` returns, which is every process that runs. `ps` can fail without a word, but it lists
/// this process if it works.
async fn whole_list<F>(patience: &Patience, list: impl Fn() -> F) -> io::Result<Vec<Running>>
where
    F: Future<Output = io::Result<Vec<Running>>>,
{
    let own = std::process::id();
    let list = &list;
    let whole = || async move {
        let listed = patience.wait(list()).await?;
        if listed.iter().any(|running| running.process.pid == own) {
            Ok(listed)
        } else {
            Err(io::Error::other("the list of the processes is not whole"))
        }
    };
    asked_again(Some(patience.end), whole).await
}

/// When the process `id` started, as [`LeftProcess::started`], or `None` if it has exited or the
/// system does not say. It stays the same when the process becomes another program.
pub(crate) async fn started(id: u32) -> Option<String> {
    started_of(|| process_with(id)).await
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
mod tests {
    use super::*;
    use crate::spawn::spawn_blocking;

    #[tokio::test]
    async fn the_start_of_a_process_is_that_of_the_list_and_gone_with_it() {
        let mut command = std::process::Command::new("cat");
        command.stdin(std::process::Stdio::piped());
        let mut cat = spawn_blocking(&mut command).unwrap();
        let listed = running().await.unwrap().into_iter();
        let mut listed = listed.map(|running| running.process);
        let listed = listed.find(|process| process.pid == cat.id()).unwrap();

        let started_at = started(cat.id()).await;

        assert!(started_at.is_some());
        assert_eq!(started_at, listed.started);
        drop(cat.stdin.take());
        cat.wait().unwrap();
        assert_eq!(started(cat.id()).await, None);
    }

    /// The clock of these tests does not run, so nobody waits for this.
    const LONG: Duration = Duration::from_secs(60);

    /// A list with the process `id` alone.
    fn only(id: u32) -> Vec<Running> {
        let process = LeftProcess {
            pid: id,
            command: "one".to_owned(),
            started: None,
        };
        let environment = String::new();
        vec![Running {
            process,
            environment,
        }]
    }

    /// Nothing is looked up or signalled with these.
    struct Unproven {
        groups: [ProcessGroup; 5],
        owner: Owner,
    }

    /// The mark of each of the groups of [`Unproven`], and what is found of it.
    const FOUND: [(Option<&str>, Option<u32>, Proof); 5] = [
        (Some("nobody is there"), None, Proof::Unknown),
        (Some("one"), Some(11), Proof::Unknown),
        (Some("proven"), Some(12), Proof::Proven),
        (None, Some(13), Proof::Unknown),
        (Some("two"), Some(14), Proof::Unknown),
    ];

    impl Unproven {
        fn new() -> Self {
            let nowhere = std::path::Path::new("/nowhere");
            Self {
                groups: [2, 3, 4, 5, 6].map(|id| ProcessGroup::orphan(id).unwrap()),
                owner: Owner::new(crate::task_dir::Whose::Trial, nowhere, nowhere, Vec::new()),
            }
        }

        /// Which of them are proven once `ask` was asked for the open files. `None` if that is unsaid.
        async fn proven<'a, F: Future<Output = Vec<io::Result<bool>>>>(
            &'a self,
            patience: &Patience,
            ask: impl Fn(Vec<Asked<'a>>) -> F,
        ) -> [Option<bool>; 5] {
            let groups = self.groups.iter().zip(FOUND);
            let groups: Vec<_> = groups
                .map(|(group, (mark, ..))| Recorded {
                    group,
                    owner: &self.owner,
                    mark,
                    proven: &[],
                })
                .collect();
            let mut all = FOUND.map(|(_, id, proof)| Members {
                processes: id
                    .into_iter()
                    .map(|id| only(id).remove(0).process)
                    .collect(),
                proof,
                is_unsaid: false,
            });
            prove_by_files(&groups, &mut all, patience, ask).await;
            all.map(|it| (!it.is_unsaid).then_some(it.proof == Proof::Proven))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_open_files_are_asked_for_once_and_not_for_a_group_without_processes() {
        let unproven = Unproven::new();
        let asked = std::cell::RefCell::new(Vec::new());
        let patience = Patience::until(Instant::now() + LONG);

        let proven = unproven.proven(&patience, |all| {
            asked.borrow_mut().push(format!("{all:?}"));
            std::future::ready(vec![Ok(false), Ok(true)])
        });

        assert_eq!(proven.await, [false, false, true, false, true].map(Some));
        let expected = "[Asked { ids: [11], mark: \"one\" }, Asked { ids: [14], mark: \"two\" }]";
        assert_eq!(*asked.borrow(), [expected]);
    }

    /// One whose files cannot be read does not keep the other one from its proof.
    #[tokio::test(start_paused = true)]
    async fn only_what_nobody_could_say_is_asked_again() {
        let failed = || Err(io::Error::other("too many open files"));
        for failures in 0..=ASK_LIMIT {
            let unproven = Unproven::new();
            let asked = std::cell::RefCell::new(Vec::new());
            let patience = Patience::until(Instant::now() + LONG);

            let proven = unproven.proven(&patience, |all| {
                asked.borrow_mut().push(all.len());
                let answers = all.iter().map(|it| match it.mark {
                    "one" if asked.borrow().len() <= failures => failed(),
                    _ => Ok(true),
                });
                std::future::ready(answers.collect())
            });

            let mut expected = [false, true, true, false, true].map(Some);
            if failures == ASK_LIMIT {
                expected[1] = None;
            }
            assert_eq!(proven.await, expected);
            let expected = [2, 1, 1];
            assert_eq!(*asked.borrow(), expected[..ASK_LIMIT.min(failures + 1)]);
        }
    }

    /// As `lsof` on a network drive that does not answer.
    #[tokio::test(start_paused = true)]
    async fn a_question_that_hangs_proves_nothing_and_leaves_time_for_the_lists() {
        let unproven = Unproven::new();
        let start = Instant::now();
        let patience = Patience::until(start + LONG);
        let asked = std::cell::Cell::new(0);
        let hangs = |_: Vec<Asked<'_>>| {
            asked.set(asked.get() + 1);
            std::future::pending()
        };

        let unsaid = [Some(false), None, Some(true), Some(false), None];
        for (times, waited) in [(1, LONG / 2), (2, LONG / 4 * 3)] {
            assert_eq!(unproven.proven(&patience, hangs).await, unsaid);
            assert_eq!(start.elapsed(), waited);
            assert_eq!(asked.get(), times);
            assert_eq!(patience.wait(async { Ok(7) }).await.unwrap(), 7);
        }

        sleep(LONG).await;
        assert_eq!(unproven.proven(&patience, hangs).await, unsaid);
        assert_eq!(asked.get(), 2, "nothing is asked after the end");
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_that_hangs_leaves_time_for_the_next_one_and_all_have_one_end() {
        let start = Instant::now();
        let patience = Patience::until(start + LONG);
        let asked = std::cell::Cell::new(0);
        let list = async || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                std::future::pending::<()>().await;
            }
            Ok(only(std::process::id()))
        };

        assert_eq!(whole_list(&patience, list).await.unwrap().len(), 1);

        assert_eq!(start.elapsed(), LONG / 2 + PAUSE);
        sleep(LONG).await;
        let start = Instant::now();
        assert!(whole_list(&patience, list).await.is_err());
        assert_eq!(asked.get(), 2, "nothing is asked after the end");
        assert_eq!(start.elapsed(), Duration::ZERO, "nor waited for");
    }

    /// The end comes during the pause, so there would be no other try after it.
    #[tokio::test(start_paused = true)]
    async fn nobody_waits_for_a_try_that_would_come_after_the_end() {
        for (left, tries) in [(PAUSE / 2, 1), (PAUSE / 2 * 3, 2)] {
            let start = Instant::now();
            let patience = Patience::until(start + left);
            let asked = std::cell::Cell::new(0);
            let fails = || {
                asked.set(asked.get() + 1);
                std::future::ready(Err(io::Error::other("too many open files")))
            };

            assert!(whole_list(&patience, fails).await.is_err());

            assert_eq!(asked.get(), tries);
            assert!(start.elapsed() < left);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_start_of_a_process_is_asked_for_again_if_that_failed_for_a_moment() {
        for failures in 0..=ASK_LIMIT {
            let asked = std::cell::Cell::new(0);
            let started = started_of(|| {
                asked.set(asked.get() + 1);
                let process = (asked.get() > failures).then(|| LeftProcess {
                    pid: 7,
                    command: "one".to_owned(),
                    started: Some("then".to_owned()),
                });
                std::future::ready(process)
            });
            let started = started.await;

            let is_known = failures < ASK_LIMIT;
            assert_eq!(started, is_known.then(|| "then".to_owned()));
            assert_eq!(asked.get(), ASK_LIMIT.min(failures + 1));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_processes_are_listed_again_if_that_failed_for_a_moment() {
        let own = std::process::id();
        let failed = || Err(io::Error::other("too many open files"));
        // A list without this process is not whole, such as an empty one.
        for fails in [failed, || Ok(Vec::new()), || Ok(only(1))] {
            for failures in 0..=ASK_LIMIT {
                let asked = std::cell::Cell::new(0);
                let patience = Patience::until(Instant::now() + LONG);
                let listed = whole_list(&patience, || {
                    asked.set(asked.get() + 1);
                    std::future::ready(if asked.get() <= failures {
                        fails()
                    } else {
                        Ok(only(own))
                    })
                });
                let listed = listed.await;

                if failures < ASK_LIMIT {
                    assert_eq!(listed.unwrap()[0].process.pid, own);
                    assert_eq!(asked.get(), failures + 1);
                } else {
                    assert!(listed.is_err());
                    assert_eq!(asked.get(), ASK_LIMIT);
                }
            }
        }
    }
}
