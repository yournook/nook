use std::cell::{Cell, RefCell};
use std::io::BufRead as _;
use std::os::unix::process::CommandExt as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::spawn::spawn_blocking;

#[tokio::test]
async fn the_start_of_a_process_is_that_of_the_list_and_gone_with_it() {
    let mut command = std::process::Command::new("cat");
    command.stdin(std::process::Stdio::piped());
    let mut cat = spawn_blocking(&mut command).unwrap();
    let group_of = async |id| {
        let listed = listed().await.unwrap();
        listed.iter().find(|it| it.id == id).map(|it| it.group)
    };
    let own_group = nix::unistd::getpgrp().as_raw().cast_unsigned();
    assert_eq!(group_of(cat.id()).await, Some(own_group));
    let listed = look(cat.id(), false).await.unwrap().running.process;

    let started_at = started(cat.id()).await;

    assert!(started_at.is_some());
    assert_eq!(started_at, listed.started);
    assert_eq!(started_now(cat.id()), started_at);
    drop(cat.stdin.take());
    cat.wait().unwrap();
    assert_eq!(group_of(cat.id()).await, None);
    assert!(look(cat.id(), false).await.is_none());
    assert_eq!(started(cat.id()).await, None);
    assert_eq!(started_now(cat.id()), None);
}

/// `ps` and `/proc` show the environment of this program. macOS hides that of its own ones.
#[tokio::test]
async fn the_environment_of_a_process_is_that_of_its_start() {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "left::stop::tests::waits_for_its_input"]);
    command.args(["--ignored", "--nocapture"]);
    command.env("NOOK_TEST_LEFT", "yes and no");
    command.stdin(std::process::Stdio::piped());
    command.stdout(std::process::Stdio::piped());
    let mut child = spawn_blocking(&mut command).unwrap();
    let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("running 1 test") {
        line.clear();
        assert_ne!(output.read_line(&mut line).unwrap(), 0);
    }

    let looked = look(child.id(), true).await.unwrap().running;

    let is_there = looked.environment.contains("NOOK_TEST_LEFT=yes and no");
    assert!(is_there, "{}", looked.environment);
    assert!(looked.process.command.contains("waits_for_its_input"));
    drop(child.stdin.take());
    child.wait().unwrap();
}

/// The clock of these tests does not run, so nobody waits for this.
const LONG: Duration = Duration::from_secs(60);

/// The answer that a look found the process `id`, with everything that was asked of it.
fn found(id: u32) -> Looked {
    let mut looked = Looked::silent(id);
    looked.running.process.command = "one".to_owned();
    looked.is_whole = true;
    looked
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
            processes: id.into_iter().map(|id| found(id).running.process).collect(),
            proof,
            ..Members::default()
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
        assert_eq!(patience.wait(async || Ok(7)).await.unwrap(), 7);
    }

    sleep(LONG).await;
    assert_eq!(unproven.proven(&patience, hangs).await, unsaid);
    assert_eq!(asked.get(), 2, "nothing is asked after the end");
}

/// A question that is only slow is not lost, and one that hangs is asked again (#665). Each takes so
/// many seconds of the minute that there is, and succeeds or fails then.
#[tokio::test(start_paused = true)]
async fn a_question_that_takes_long_goes_on_beside_a_second_one() {
    const NEVER: u64 = 1000;
    // What the two do, which of them answers, after how many seconds, and how often was asked.
    for (first, second, answers, after, times) in [
        ((0, true), (0, true), Some(1), 0, 1),
        ((29, true), (0, true), Some(1), 29, 1),
        ((29, false), (0, true), None, 29, 1),
        // As a slow `ps`, which takes as long each time.
        ((50, true), (50, true), Some(1), 50, 2),
        ((NEVER, true), (3, true), Some(2), 33, 2),
        // One of them fails, and the other one still answers.
        ((40, false), (20, true), Some(2), 50, 2),
        ((50, true), (10, false), Some(1), 50, 2),
        ((40, false), (20, false), None, 50, 2),
        ((50, false), (10, false), None, 50, 2),
        // The answer comes after the time is over.
        ((61, true), (31, true), None, 60, 2),
        ((NEVER, true), (NEVER, true), None, 60, 2),
        ((40, false), (NEVER, true), None, 60, 2),
    ] {
        let start = Instant::now();
        let patience = Patience::until(start + LONG);
        let asked = Cell::new(0);
        let ask = || {
            asked.set(asked.get() + 1);
            let number = asked.get();
            let (takes, succeeds) = if number == 1 { first } else { second };
            async move {
                sleep(Duration::from_secs(takes)).await;
                let failed = || io::Error::other("too many open files");
                succeeds.then_some(number).ok_or_else(failed)
            }
        };

        let answer = patience.wait(ask).await.ok();

        let case = format!("{first:?} {second:?}");
        assert_eq!(answer, answers, "{case}");
        assert_eq!(start.elapsed().as_secs(), after, "{case}");
        assert_eq!(asked.get(), times, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_is_asked_after_the_end() {
    let start = Instant::now();
    let patience = Patience::until(start + LONG);
    let asked = Cell::new(0);
    let ask = async || {
        asked.set(asked.get() + 1);
        Ok(7)
    };
    for (waits, times) in [(LONG / 2, 1), (LONG / 2, 1), (LONG, 1)] {
        sleep(waits).await;
        let is_over = start.elapsed() >= LONG;
        let before = Instant::now();
        assert_eq!(in_time(&patience, ask).await.is_err(), is_over);
        assert_eq!(asked.get(), times);
        assert_eq!(before.elapsed(), Duration::ZERO, "nor is it waited for");
    }
}

/// The process `id` in a list, in a group that nobody asks for.
fn alone(id: u32) -> Listed {
    Listed { id, group: 0 }
}

/// It can have started another one, which the list does not have (#665).
#[tokio::test]
async fn a_group_is_not_empty_if_its_process_ended_between_the_list_and_the_look() {
    // No process has an ID as high as these.
    let groups = [2_000_000_000, 2_000_000_100].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(crate::task_dir::Whose::Trial, nowhere, nowhere, Vec::new());
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
    });
    let ended = Listed {
        id: 2_000_000_001,
        group: 2_000_000_000,
    };
    let list = async || Ok(vec![alone(std::process::id()), ended]);
    let look = |_| std::future::ready(None);

    let few = few(&recorded, list, look).await.unwrap();

    let members = recorded.each_ref().map(|group| group.members(&few));
    assert!(
        members
            .iter()
            .all(|(members, _)| members.processes.is_empty())
    );
    let unsaid = members.each_ref().map(|(members, _)| members.is_unsaid);
    assert_eq!(unsaid, [true, false]);
    assert_eq!(members.map(|(_, is_whole)| is_whole), [false, true]);
}

/// A signal follows from it, and the group can be another one after a long time.
#[tokio::test(start_paused = true)]
async fn an_answer_that_took_too_long_is_none_for_a_signal() {
    for (depends, took, is_answered) in [(true, 4, true), (true, 6, false), (false, 60, true)] {
        let answer = async {
            sleep(Duration::from_secs(took)).await;
            Ok(7)
        };
        let answered = while_it_holds(depends, answer).await;
        assert_eq!(answered.is_ok(), is_answered, "{depends} {took}");
    }
}

#[tokio::test(start_paused = true)]
async fn only_what_shows_the_environments_can_be_an_old_answer() {
    let list = async || {
        sleep(Duration::from_secs(6)).await;
        Ok(vec![alone(std::process::id())])
    };
    let look = |_| std::future::ready(None);
    for shows in [true, false] {
        let patience = Patience::until(Instant::now() + Duration::from_secs(60));
        let few = few_in_time(&[], &patience, shows, list, look).await;
        assert_eq!(few.is_ok(), shows);
    }
}

/// One process that the system says nothing of would take the time of all others (#665).
#[tokio::test(start_paused = true)]
async fn a_look_that_hangs_ends_before_the_answer_about_the_others_is_too_old() {
    let mut leads = [(); 2].map(|()| {
        let mut command = std::process::Command::new("cat");
        command.stdin(std::process::Stdio::piped()).process_group(0);
        spawn_blocking(&mut command).unwrap()
    });
    let [hangs, answers] = leads.each_ref().map(std::process::Child::id);
    let groups = [hangs, answers].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(crate::task_dir::Whose::Trial, nowhere, nowhere, Vec::new());
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
    });
    let list = async || {
        sleep(Duration::from_secs(2)).await;
        Ok([std::process::id(), hangs, answers].map(alone).to_vec())
    };
    let look = |id| async move {
        if id == hangs {
            std::future::pending::<()>().await;
        }
        // Slow, but not lost.
        sleep(Duration::from_secs(1)).await;
        Some(found(id))
    };
    let patience = Patience::until(Instant::now() + Duration::from_secs(60));

    let few = few_in_time(&recorded, &patience, false, list, look).await;

    let few = few.unwrap();
    let members = recorded.each_ref().map(|group| group.members(&few));
    let commands = members.each_ref().map(|(it, _)| &*it.processes[0].command);
    assert_eq!(commands, ["", "one"]);
    assert_eq!(
        members.each_ref().map(|(_, is_whole)| *is_whole),
        [false, true]
    );
    for child in &mut leads {
        drop(child.stdin.take());
        child.wait().unwrap();
    }
}

/// Reading the arguments of all processes is what is slow on a busy Mac (#665).
#[tokio::test]
async fn only_a_process_that_counts_is_looked_at_and_one_without_a_word_is_still_there() {
    // One leads a group, and the other one is in that of this process.
    let [mut leads, mut elsewhere] = [true, false].map(|leads| {
        let mut command = std::process::Command::new("cat");
        command.stdin(std::process::Stdio::piped());
        if leads {
            command.process_group(0);
        }
        spawn_blocking(&mut command).unwrap()
    });
    let own = std::process::id();
    let groups = [leads.id(), elsewhere.id()].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(crate::task_dir::Whose::Trial, nowhere, nowhere, Vec::new());
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
    });
    for says in [true, false] {
        let looked_at = RefCell::new(Vec::new());
        let list = async || Ok([own, elsewhere.id(), leads.id()].map(alone).to_vec());
        let look = |id| {
            looked_at.borrow_mut().push(id);
            std::future::ready(says.then(|| found(id)))
        };

        let few = few(&recorded, list, look).await.unwrap();

        assert_eq!(*looked_at.borrow(), [elsewhere.id(), leads.id()]);
        // What nobody could say of the first group is none of the second one, which has no process.
        let are_whole = recorded.each_ref().map(|group| group.members(&few).1);
        assert_eq!(are_whole, [says, true]);
        let mut few: Vec<_> = { few.looked.iter() }
            .map(|it| (it.running.process.pid, &*it.running.process.command))
            .collect();
        few.sort_unstable();
        let mut expected = if says {
            vec![(leads.id(), "one"), (elsewhere.id(), "one")]
        } else {
            // The other one has only the ID of a leader, so it is not said to be in a group.
            vec![(leads.id(), "")]
        };
        expected.sort_unstable();
        assert_eq!(few, expected);
    }
    for child in [&mut leads, &mut elsewhere] {
        drop(child.stdin.take());
        child.wait().unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn many_processes_are_looked_at_a_few_at_a_time_and_listed_in_order() {
    // No process has an ID as high as these.
    let many: Vec<u32> = (0..20).map(|number| 2_000_000_000 + number).collect();
    let groups: Vec<_> = { many.iter() }
        .map(|id| ProcessGroup::orphan(*id).unwrap())
        .collect();
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(crate::task_dir::Whose::Trial, nowhere, nowhere, Vec::new());
    let recorded: Vec<_> = { groups.iter() }
        .map(|group| Recorded {
            group,
            owner: &owner,
            mark: None,
            proven: &[],
        })
        .collect();
    let listed = [&[std::process::id()], &*many].concat();
    let list = async || Ok(listed.iter().copied().map(alone).collect());
    let (at_once, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let look = |id: u32| {
        let (at_once, most) = (at_once.clone(), most.clone());
        async move {
            most.fetch_max(at_once.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            // The first ones take longest.
            sleep(Duration::from_millis((2_000_000_100 - id).into())).await;
            at_once.fetch_sub(1, Ordering::SeqCst);
            Some(found(id))
        }
    };

    let few = few(&recorded, list, look).await.unwrap();

    let few: Vec<_> = { few.looked.iter() }
        .map(|it| it.running.process.pid)
        .collect();
    assert_eq!(few, many);
    assert_eq!(most.load(Ordering::SeqCst), AT_ONCE);
}

#[test]
fn all_is_said_unless_nobody_knows_who_has_a_file_open_or_what_a_process_is() {
    for (proof, is_unsaid, is_whole, is_all_said) in [
        (Proof::Unknown, false, true, true),
        (Proof::Unknown, true, true, false),
        (Proof::Unknown, false, false, false),
        // What is not known of one changes nothing if another one proves the group.
        (Proof::Proven, false, false, true),
        (Proof::Gone, false, true, true),
    ] {
        let mut members = Members {
            proof,
            is_unsaid,
            ..Members::default()
        };

        members.note_what_was_said(is_whole);

        let case = format!("{proof:?} {is_unsaid} {is_whole}");
        assert_eq!(members.is_all_said, is_all_said, "{case}");
        assert_eq!(members.is_unsaid, !is_all_said, "{case}");
    }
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
            std::future::ready(Err::<(), _>(io::Error::other("too many open files")))
        };

        assert!(in_time(&patience, fails).await.is_err());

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
    for fails in [failed, || Ok(Vec::new()), || Ok(vec![alone(1)])] {
        for failures in 0..=ASK_LIMIT {
            let asked = std::cell::Cell::new(0);
            let patience = Patience::until(Instant::now() + LONG);
            let list = || {
                asked.set(asked.get() + 1);
                std::future::ready(if asked.get() <= failures {
                    fails()
                } else {
                    Ok(vec![alone(own)])
                })
            };
            let look = |id| std::future::ready(Some(found(id)));
            let listed = in_time(&patience, || few(&[], list, look)).await;

            if failures < ASK_LIMIT {
                let few = listed.expect("it is answered");
                assert!(few.looked.is_empty(), "nothing of it counts");
                assert_eq!(asked.get(), failures + 1);
            } else {
                assert!(listed.is_err());
                assert_eq!(asked.get(), ASK_LIMIT);
            }
        }
    }
}
