use std::cell::{Cell, RefCell};
use std::io::{BufRead as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::system::spawn::spawn_blocking;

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
    command.args(["--exact", "system::left::stop::tests::waits_for_its_input"]);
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
            owner: Owner::new(
                crate::system::task_dir::Whose::Trial,
                nowhere,
                nowhere,
                Vec::new(),
            ),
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
                asked: &NOT_ASKED,
            })
            .collect();
        let mut all = FOUND.map(|(_, id, proof)| Members {
            processes: id.into_iter().map(|id| found(id).running.process).collect(),
            proof,
            ..Members::default()
        });
        let seen_at = all.each_ref().map(|it| it.seen_at);
        prove_by_files(&groups, &mut all, patience, ask).await;
        // Nobody has asked again who is in the group, however long this took.
        assert_eq!(all.each_ref().map(|it| it.seen_at), seen_at);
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

/// Nobody has looked at a process before.
static NOT_ASKED: BTreeMap<u32, u32> = BTreeMap::new();

/// The process `id` in a list, in a group that nobody asks for.
fn alone(id: u32) -> Listed {
    Listed { id, group: 0 }
}

/// From here on, no process has an ID as high as this.
const NOBODY: u32 = 2_000_000_000;

/// It can have started another one, which the list does not have (#665). That is so whenever it ends
/// before the answer is complete, also after a look that said all of it.
#[tokio::test]
async fn a_group_is_not_empty_if_its_process_has_ended_since_the_list() {
    let groups = [NOBODY, NOBODY + 100].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
        asked: &NOT_ASKED,
    });
    let ended = Listed {
        id: NOBODY + 1,
        group: NOBODY,
    };
    for is_looked_at in [false, true] {
        let look = |id| std::future::ready(is_looked_at.then(|| found(id)));
        let until = Instant::now() + LONG;

        let few = few(&recorded, vec![ended], until, LooksFor::Proof, look).await;

        assert_eq!(few[0].looked.is_some(), is_looked_at);
        let members = recorded.each_ref().map(|group| group.members(&few));
        assert!({ members.iter() }.all(|(members, _)| members.processes.is_empty()));
        let unsaid = members.each_ref().map(|(members, _)| members.is_unsaid);
        assert_eq!(unsaid, [true, false], "{is_looked_at}");
        assert_eq!(members.map(|(_, is_whole)| is_whole), [false, true]);
    }
}

/// A process that waits until it is dropped.
struct Waits(std::process::Child);

impl Waits {
    /// It leads the group `of`, or is in that one.
    fn in_group(of: Option<u32>) -> Self {
        let mut command = std::process::Command::new("cat");
        command.stdin(std::process::Stdio::piped());
        command.process_group(of.map_or(0, u32::cast_signed));
        Self(spawn_blocking(&mut command).unwrap())
    }

    fn id(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// The process `id` with its start, as it was known when it was proven.
fn known(id: u32) -> LeftProcess {
    LeftProcess {
        started: Some("then".to_owned()),
        ..found(id).running.process
    }
}

/// The answer that this is still the one that was [`known`].
fn found_again(id: u32) -> Looked {
    let mut looked = found(id);
    looked.running.process = known(id);
    looked
}

/// A step with hundreds of processes, such as a build, makes the Mac slow by itself. Neither it nor the
/// small one beside it may lose its proof because of that (#665).
#[tokio::test(start_paused = true)]
async fn a_large_group_keeps_no_other_one_from_its_proof() {
    const MANY: u32 = 1000;
    let small = Waits::in_group(None);
    let groups = [NOBODY, small.id()].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let of_large: Vec<_> = (1..=MANY).map(|number| known(NOBODY + number)).collect();
    let of_small = [known(small.id())];
    let recorded = [&of_large[..], &of_small];
    let recorded: Vec<_> = { groups.iter().zip(recorded) }
        .map(|(group, proven)| Recorded {
            group,
            owner: &owner,
            mark: None,
            proven,
            asked: &NOT_ASKED,
        })
        .collect();
    let large = of_large.iter().map(|it| Listed {
        id: it.pid,
        group: NOBODY,
    });
    let own = [std::process::id(), small.id()].map(alone);
    let listed: Vec<_> = large.chain(own).collect();
    let list = async || Ok(listed.clone());
    let look = |id| async move {
        sleep(Duration::from_millis(200)).await;
        Some(found_again(id))
    };
    // Half of the time is left for the question who has a file open. No look goes on for longer than what the
    // list has shown holds.
    for (looks, left, takes) in [
        (LooksFor::Signal, 60, 5),
        (LooksFor::Signal, 3, 3),
        (LooksFor::Proof, 60, 5),
        (LooksFor::Proof, 4, 2),
    ] {
        let start = Instant::now();
        let patience = Patience::until(start + Duration::from_secs(left));

        let few = few_in_time(&recorded, &patience, looks, list, look).await;

        let few = few.unwrap();
        let case = format!("{looks:?} {left}");
        let took = start.elapsed();
        let off = took.abs_diff(Duration::from_secs(takes));
        assert!(off < Duration::from_secs(1), "{case}: {took:?}");
        let (members, is_whole) = recorded[1].members(&few);
        assert_eq!((members.proof, is_whole), (Proof::Proven, true), "{case}");
        // What nobody has looked at has not ended, and all of it is in the answer.
        assert_eq!(few.len(), of_large.len() + 1);
        let looked_at = few.iter().filter(|it| it.looked.is_some()).count();
        assert!(looked_at > AT_ONCE, "{case}: {looked_at}");
    }
}

/// After a signal, nobody knows the start of any of them. The one of the small group is known in time all
/// the same.
#[tokio::test(start_paused = true)]
async fn a_large_group_keeps_nobody_from_the_start_of_what_is_in_another_one() {
    let small = Waits::in_group(None);
    let groups = [NOBODY, small.id()].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
        asked: &NOT_ASKED,
    });
    let large = (1..=1000).map(|number| Listed {
        id: NOBODY + number,
        group: NOBODY,
    });
    let own = [std::process::id(), small.id()].map(alone);
    let listed: Vec<_> = large.chain(own).collect();
    let list = async || Ok(listed.clone());
    let look = |id| async move {
        sleep(Duration::from_millis(200)).await;
        Some(found_again(id))
    };
    let patience = Patience::until(Instant::now() + Duration::from_secs(2));

    let few = few_in_time(&recorded, &patience, LooksFor::Starts, list, look).await;

    let (members, _) = recorded[1].members(&few.unwrap());
    assert!(members.processes[0].started.is_some());
}

/// Only the environment of the last one can prove it, and no look has the time for all of them.
#[tokio::test(start_paused = true)]
async fn each_process_of_a_large_group_gets_its_turn_in_one_of_the_looks() {
    let group = ProcessGroup::orphan(NOBODY).unwrap();
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let ids: Vec<u32> = (1..=100).map(|number| NOBODY + number).collect();
    let mut asked = BTreeMap::new();
    // Each look has time for 40, and the last one begins again with those of the first one.
    for looked_at in [&ids[..40], &ids[40..80], &[&ids[80..], &ids[..20]].concat()] {
        let recorded = Recorded {
            group: &group,
            owner: &owner,
            mark: None,
            proven: &[],
            asked: &asked,
        };
        let listed = ids.iter().map(|id| Listed {
            id: *id,
            group: NOBODY,
        });
        let look = |id| async move {
            sleep(Duration::from_secs(1)).await;
            Some(found(id))
        };
        let until = Instant::now() + Duration::from_millis(4500);

        let few = few(&[recorded], listed.collect(), until, LooksFor::Proof, look).await;

        let now: BTreeSet<u32> = { few.iter() }
            .filter(|it| it.is_asked)
            .map(|it| it.id)
            .collect();
        assert_eq!(now, looked_at.iter().copied().collect());
        for id in now {
            *asked.entry(id).or_default() += 1;
        }
    }
}

/// One proof is enough, so a signal does not wait for more. The others are still there.
#[tokio::test(start_paused = true)]
async fn for_a_signal_nobody_looks_at_more_than_one_proof_needs() {
    let leader = Waits::in_group(None);
    let [earlier, new] = [(); 2].map(|()| Waits::in_group(Some(leader.id())));
    let group = ProcessGroup::orphan(leader.id()).unwrap();
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let ids = [&leader, &earlier, &new].map(Waits::id);
    let listed = ids.map(|id| Listed {
        id,
        group: leader.id(),
    });
    // Who was proven before, whether the leader says something, and at whom is looked in which order.
    for (proven, says, looks, looked_at, proof) in [
        (&ids[..2], true, LooksFor::Signal, &ids[..2], Proof::Proven),
        (&ids[..2], false, LooksFor::Signal, &ids[..2], Proof::Proven),
        (
            &ids[..1],
            false,
            LooksFor::Signal,
            &ids[..1],
            Proof::Unknown,
        ),
        // Whatever was not looked at cannot prove it, and nothing says that it ended.
        (&[], true, LooksFor::Signal, &ids[..1], Proof::Unknown),
        (&ids[1..2], true, LooksFor::Proof, &ids[..], Proof::Proven),
        // After the signal, those whose start is not known yet are looked at, and no others.
        (&ids[..1], true, LooksFor::Starts, &ids[1..], Proof::Unknown),
        (&ids[..], true, LooksFor::Starts, &[], Proof::Unknown),
        (&[], true, LooksFor::Starts, &ids[..], Proof::Unknown),
    ] {
        let proven: Vec<_> = proven.iter().copied().map(known).collect();
        let recorded = Recorded {
            group: &group,
            owner: &owner,
            mark: None,
            proven: &proven,
            asked: &NOT_ASKED,
        };
        let asked = RefCell::new(Vec::new());
        let look = |id| {
            asked.borrow_mut().push(id);
            std::future::ready((says || id != ids[0]).then(|| found_again(id)))
        };
        let until = Instant::now() + LONG;

        let few = few(&[recorded], listed.to_vec(), until, looks, look).await;

        let case = format!("{proven:?} {says} {looks:?}");
        assert_eq!(*asked.borrow(), looked_at, "{case}");
        let recorded = Recorded {
            group: &group,
            owner: &owner,
            mark: None,
            proven: &proven,
            asked: &NOT_ASKED,
        };
        let (members, _) = recorded.members(&few);
        assert_eq!(members.proof, proof, "{case}");
        assert_eq!(members.processes.len(), 3, "{case}");
        assert_eq!(members.asked, looked_at, "{case}");
    }

    // The leader proves it at once, so nobody waits for the other one, which hangs.
    let proven = [ids[0], ids[1]].map(known);
    let recorded = Recorded {
        group: &group,
        owner: &owner,
        mark: None,
        proven: &proven,
        asked: &NOT_ASKED,
    };
    let look = |id| async move {
        if id != ids[0] {
            std::future::pending::<()>().await;
        }
        Some(found_again(id))
    };
    let start = Instant::now();
    let until = start + LONG;
    let few = few(&[recorded], listed.to_vec(), until, LooksFor::Signal, look).await;
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert_eq!(few.iter().filter(|it| it.looked.is_some()).count(), 1);
}

/// One process that the system says nothing of would take the time of all others (#665).
#[tokio::test(start_paused = true)]
async fn a_look_that_hangs_ends_before_the_answer_about_the_others_is_too_old() {
    let leads = [(); 2].map(|()| Waits::in_group(None));
    let [hangs, answers] = leads.each_ref().map(Waits::id);
    let groups = [hangs, answers].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
        asked: &NOT_ASKED,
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

    let few = few_in_time(&recorded, &patience, LooksFor::Signal, list, look).await;

    let few = few.unwrap();
    let members = recorded.each_ref().map(|group| group.members(&few));
    let commands = members.each_ref().map(|(it, _)| &*it.processes[0].command);
    assert_eq!(commands, ["", "one"]);
    assert_eq!(
        members.each_ref().map(|(_, is_whole)| *is_whole),
        [false, true]
    );
}

/// After a signal, what was seen proves the group for a moment only. A slow look at a process of another
/// group must not move that (#665).
#[tokio::test(start_paused = true)]
async fn what_is_in_a_group_was_seen_right_after_the_list_however_long_the_looks_take() {
    let leads = [(); 2].map(|()| Waits::in_group(None));
    let [slow, stays] = leads.each_ref().map(Waits::id);
    let groups = [slow, stays].map(|id| ProcessGroup::orphan(id).unwrap());
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
        asked: &NOT_ASKED,
    });
    let list_takes = Duration::from_secs(1);
    let look_takes = Duration::from_millis(1_900);
    let list = async || {
        sleep(list_takes).await;
        Ok([std::process::id(), slow, stays].map(alone).to_vec())
    };
    let look = |id| async move {
        if id == slow {
            sleep(look_takes).await;
        }
        Some(found(id))
    };
    for looks in [LooksFor::Proof, LooksFor::Signal, LooksFor::Starts] {
        let start = Instant::now();
        let patience = Patience::until(start + LONG);

        let few = few_in_time(&recorded, &patience, looks, list, look).await;

        let (members, _) = recorded[1].members(&few.unwrap());
        assert_eq!(start.elapsed(), list_takes + look_takes, "{looks:?}");
        assert_eq!(members.processes.len(), 1, "{looks:?}");
        assert_eq!(members.seen_at, Some(start + list_takes), "{looks:?}");
    }
}

/// The ID can have been given out again since the list, so this says nothing about the group that had it.
#[tokio::test]
async fn what_got_into_a_group_only_after_the_list_was_not_seen_there() {
    // Whether the list still had it in a group with that ID.
    for was_listed in [false, true] {
        let mut command = std::process::Command::new(nook_test_support::fakes());
        let test = std::process::id().to_string();
        command.args(["stay", &test, "read", "group", "say", "read", "exit"]);
        command.stdin(std::process::Stdio::piped());
        command.stdout(std::process::Stdio::piped());
        let mut child = spawn_blocking(&mut command).unwrap();
        let (input, output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (id, pipes) = (
            child.id(),
            RefCell::new((input, std::io::BufReader::new(output))),
        );
        let group = ProcessGroup::orphan(id).unwrap();
        let nowhere = std::path::Path::new("/nowhere");
        let owner = Owner::new(
            crate::system::task_dir::Whose::Trial,
            nowhere,
            nowhere,
            Vec::new(),
        );
        let recorded = Recorded {
            group: &group,
            owner: &owner,
            mark: None,
            proven: &[],
            asked: &NOT_ASKED,
        };
        let listed = Listed {
            id,
            group: if was_listed { id } else { 0 },
        };
        let look = |id| {
            let (input, output) = &mut *pipes.borrow_mut();
            input.write_all(b"\n").unwrap();
            output.read_line(&mut String::new()).unwrap();
            std::future::ready(Some(found(id)))
        };
        let until = Instant::now() + LONG;

        let few = few(&[recorded], vec![listed], until, LooksFor::Proof, look).await;

        let recorded = Recorded {
            group: &group,
            owner: &owner,
            mark: None,
            proven: &[],
            asked: &NOT_ASKED,
        };
        let (members, _) = recorded.members(&few);
        drop(pipes);
        child.wait().unwrap();
        assert_eq!(members.processes.len(), 1, "{was_listed}");
        assert_eq!(members.seen_at, None, "{was_listed}");
    }
}

/// What the step still starts gets there after the list, and must not hide what was there before.
#[test]
fn one_process_that_was_seen_in_a_group_is_enough_whatever_got_there_later() {
    let leader = Waits::in_group(None);
    let other = Waits::in_group(Some(leader.id()));
    let group = ProcessGroup::orphan(leader.id()).unwrap();
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let recorded = Recorded {
        group: &group,
        owner: &owner,
        mark: None,
        proven: &[],
        asked: &NOT_ASKED,
    };
    let now = Some(Instant::now());
    for seen in [[now, None], [None, now]] {
        let few = [(&leader, seen[0]), (&other, seen[1])].map(|(process, seen_at)| Counted {
            id: process.id(),
            was_in: [(leader.id(), seen_at)].into(),
            is_asked: false,
            looked: None,
        });

        let (members, _) = recorded.members(&few);

        assert_eq!(members.processes.len(), 2);
        assert_eq!(members.seen_at, now);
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
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let recorded = groups.each_ref().map(|group| Recorded {
        group,
        owner: &owner,
        mark: None,
        proven: &[],
        asked: &NOT_ASKED,
    });
    for says in [true, false] {
        let looked_at = RefCell::new(Vec::new());
        let listed = [own, elsewhere.id(), leads.id()].map(alone).to_vec();
        let look = |id| {
            looked_at.borrow_mut().push(id);
            std::future::ready(says.then(|| found(id)))
        };

        let few = few(
            &recorded,
            listed,
            Instant::now() + LONG,
            LooksFor::Proof,
            look,
        )
        .await;

        let mut expected = [elsewhere.id(), leads.id()];
        expected.sort_unstable();
        assert_eq!(*looked_at.borrow(), expected);
        // The other one has only the ID of a leader, so it is in no group, whatever is said of it.
        let members = recorded.each_ref().map(|group| group.members(&few));
        let commands = members.each_ref().map(|(members, _)| {
            let processes = members.processes.iter();
            processes.map(|it| &*it.command).collect::<Vec<_>>()
        });
        assert_eq!(commands, [vec![if says { "one" } else { "" }], vec![]]);
        assert_eq!(members.map(|(_, is_whole)| is_whole), [says, true]);
    }
    for child in [&mut leads, &mut elsewhere] {
        drop(child.stdin.take());
        child.wait().unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn many_processes_are_looked_at_a_few_at_a_time_and_listed_in_order() {
    let many: Vec<u32> = (0..20).map(|number| NOBODY + number).collect();
    let groups: Vec<_> = { many.iter() }
        .map(|id| ProcessGroup::orphan(*id).unwrap())
        .collect();
    let nowhere = std::path::Path::new("/nowhere");
    let owner = Owner::new(
        crate::system::task_dir::Whose::Trial,
        nowhere,
        nowhere,
        Vec::new(),
    );
    let recorded: Vec<_> = { groups.iter() }
        .map(|group| Recorded {
            group,
            owner: &owner,
            mark: None,
            proven: &[],
            asked: &NOT_ASKED,
        })
        .collect();
    let listed = many.iter().rev().copied().map(alone).collect();
    let (at_once, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let look = |id: u32| {
        let (at_once, most) = (at_once.clone(), most.clone());
        async move {
            most.fetch_max(at_once.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            // The first ones take longest.
            sleep(Duration::from_millis((NOBODY + 100 - id).into())).await;
            at_once.fetch_sub(1, Ordering::SeqCst);
            Some(found(id))
        }
    };

    let few = few(
        &recorded,
        listed,
        Instant::now() + LONG,
        LooksFor::Proof,
        look,
    )
    .await;

    let looked = few.iter().map(|it| it.looked.as_ref().unwrap());
    let looked: Vec<_> = looked.map(|it| it.running.process.pid).collect();
    assert_eq!(looked, many);
    assert!(few.iter().map(|it| it.id).eq(many));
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
            let listed = few_in_time(&[], &patience, LooksFor::Proof, list, look).await;

            if failures < ASK_LIMIT {
                let few = listed.expect("it is answered");
                assert!(few.is_empty(), "nothing of it counts");
                assert_eq!(asked.get(), failures + 1);
            } else {
                assert!(listed.is_err());
                assert_eq!(asked.get(), ASK_LIMIT);
            }
        }
    }
}
