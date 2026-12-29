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
    assert_eq!(started_now(cat.id()), started_at);
    drop(cat.stdin.take());
    cat.wait().unwrap();
    assert_eq!(started(cat.id()).await, None);
    assert_eq!(started_now(cat.id()), None);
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
        let begin = Instant::now();
        let patience = Patience::until(begin + LONG);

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
        let times = ASK_LIMIT.min(failures + 1);
        assert_eq!(*asked.borrow(), expected[..times]);
        // What made it fail gets a moment to pass, but the first question comes at once.
        let pauses = u32::try_from(times).unwrap() - 1;
        assert_eq!(begin.elapsed(), pauses * PAUSE);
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
