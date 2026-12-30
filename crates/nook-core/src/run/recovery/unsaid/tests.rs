use std::cell::{Cell, RefCell};
use std::io;

use nook_protocol::event::ProcessGroupStarted;

use super::*;
use crate::records::store::fixture::created;
use crate::records::task::TaskState::{self, Error as Errored, Preparing, Running, Verifying};
use crate::run::recovery::groups::tests::{
    App, Group as Started, IGNORES, failed, job, leader_of, made_up, no_others, nobody_says, there,
    wait_until_ended,
};
use crate::run::recovery::{Recovered, recover_in, recover_with, recover_without_an_answer};
use crate::system::boot::boot_id;
use crate::system::left::group::{Members, Patience, Proof, Recorded};
use crate::system::task_dir::{self, Whose};

impl Unsaid {
    /// The task of `app` with these `groups`, of which nobody has said anything yet.
    fn of_task(app: &App, mut groups: Vec<Group>) -> Self {
        nobody_says(groups.iter_mut().collect());
        let open = OpenTask {
            project: "app".parse().unwrap(),
            git_dir: app.home.path().join("repo/.git"),
            task: app.store.task(app.id).unwrap(),
            groups,
        };
        Self {
            tasks: vec![open],
            others: Vec::new(),
        }
    }
}

/// Nobody stops a task.
fn goes_on(_: &ProjectName, _: TaskId) -> bool {
    false
}

/// What a look finds of `running`, which it proves.
fn proven(running: &Started) -> Vec<Members> {
    vec![if running.runs() {
        there(running, Proof::Proven)
    } else {
        Members::default()
    }]
}

/// The system is slow at the first look, which is longer than a start of the daemon can wait. The
/// signals come then, and SIGKILL to what ignores the first one.
#[tokio::test(start_paused = true)]
async fn a_process_that_is_proven_only_at_the_second_look_is_stopped_then() {
    let app = App::new();
    let running = Started::of(IGNORES, &app.worktree());
    let unsaid = Unsaid::of_task(&app, vec![made_up(&app, &running)]);
    let start = Instant::now();
    let looks = Cell::new(0);
    let asked_at = RefCell::new(Vec::new());
    let settled = Cell::new(None);
    let look = async |groups: Vec<&mut Group>| {
        looks.set(looks.get() + 1);
        let is_slow = looks.get() == 1;
        let ask = async |_: &[Recorded<'_>], patience: &Patience| {
            asked_at.borrow_mut().push(start.elapsed());
            if is_slow {
                return patience.wait(std::future::pending::<io::Result<_>>).await;
            }
            Ok(proven(&running))
        };
        let lists = Cell::new(0);
        let list = async |_: &[Recorded<'_>], _: &Patience| {
            lists.set(lists.get() + 1);
            if lists.get() > 2 {
                // After SIGKILL.
                wait_until_ended(&running);
            }
            Ok(proven(&running))
        };
        groups::stop_with(ask, list, no_others, groups, true, each_look()).await;
    };

    let settle = |open: OpenTask| {
        assert_eq!(open.groups[0].still_runs(app.id), None);
        settled.set(Some(start.elapsed()));
    };
    unsaid.look_again_with(look, goes_on, settle).await;

    assert!(!running.runs());
    assert_eq!(looks.get(), 2);
    let asked_at = asked_at.borrow();
    let second = Duration::from_secs(10) + PAUSE;
    assert_eq!(asked_at.first(), Some(&Duration::ZERO), "at once");
    assert!(asked_at.iter().any(|at| *at >= second), "{asked_at:?}");
    // The first one gets ten seconds and no more, and the second one ends what ignores SIGTERM after 15.
    let settled = settled.get().unwrap();
    let moment = Duration::from_secs(1);
    let expected = second + Duration::from_secs(15);
    assert!(
        settled >= expected && settled < expected + moment,
        "{settled:?}"
    );
}

/// SIGTERM comes late in a look and ends all that proved the group, and nobody says anything until that look
/// is over. A pause would take the time in which what is left still proves the group.
#[tokio::test(start_paused = true)]
async fn the_next_look_comes_at_once_after_a_signal_whose_end_nobody_has_seen() {
    let app = App::new();
    let running = Started::of(IGNORES, &app.worktree());
    let unsaid = Unsaid::of_task(&app, vec![made_up(&app, &running)]);
    let start = Instant::now();
    let looked_at = RefCell::new(Vec::new());
    let look = async |groups: Vec<&mut Group>| {
        looked_at.borrow_mut().push(start.elapsed().as_secs());
        let is_first = looked_at.borrow().len() == 1;
        let ask = async |_: &[Recorded<'_>], _: &Patience| {
            Ok(vec![if is_first {
                leader_of(&running)
            } else {
                Members {
                    is_all_said: true,
                    ..job(&running, Some("then"))
                }
            }])
        };
        let lists = Cell::new(0);
        let list = async |_: &[Recorded<'_>], patience: &Patience| {
            lists.set(lists.get() + 1);
            match (is_first, lists.get()) {
                (true, 1) => {
                    tokio::time::sleep_until(start + Duration::from_secs(17)).await;
                    Ok(vec![leader_of(&running)])
                }
                (true, _) => patience.wait(std::future::pending).await,
                (false, 1 | 2) => Ok(vec![there(&running, Proof::Proven)]),
                (false, _) => {
                    wait_until_ended(&running);
                    Ok(vec![Members::default()])
                }
            }
        };
        groups::stop_with(ask, list, no_others, groups, true, each_look()).await;
    };

    let settle = |open: OpenTask| assert_eq!(open.groups[0].still_runs(app.id), None);
    unsaid.look_again_with(look, goes_on, settle).await;

    assert!(!running.runs());
    assert_eq!(*looked_at.borrow(), [0, 20]);
}

/// The daemon must not ask for ever, and a person has to know then.
#[tokio::test(start_paused = true)]
async fn it_is_looked_again_for_five_minutes_and_then_a_person_has_to_look() {
    let app = App::new();
    let [of_task, of_teardown] = [(); 2].map(|()| Started::in_dir(&app.worktree()));
    let mut unsaid = Unsaid::of_task(&app, vec![made_up(&app, &of_task)]);
    let mut other = made_up(&app, &of_teardown);
    nobody_says(vec![&mut other]);
    unsaid.others.push(other);
    let start = Instant::now();
    let looks = RefCell::new(Vec::new());
    let settled = Cell::new(None);
    let look = async |groups: Vec<&mut Group>| {
        looks.borrow_mut().push(start.elapsed().as_secs());
        assert_eq!(groups.len(), 2);
        sleep(Duration::from_secs(1)).await;
        nobody_says(groups);
    };

    let settle = |open: OpenTask| {
        assert!(open.groups[0].still_runs(app.id).is_some());
        settled.set(Some(start.elapsed().as_secs()));
    };
    unsaid.look_again_with(look, goes_on, settle).await;

    let looks = looks.borrow();
    assert_eq!(looks[..3], [0, 6, 12]);
    assert_eq!(looks.last(), Some(&300));
    assert_eq!(settled.get(), Some(301));
    assert!(of_task.runs() && of_teardown.runs());
}

/// Nothing of it runs, and what has its ID now is nobody's business.
#[tokio::test(start_paused = true)]
async fn an_id_that_was_given_out_again_before_the_second_look_gets_no_signal() {
    let app = App::new();
    let running = Started::in_dir(&app.worktree());
    let unsaid = Unsaid::of_task(&app, vec![made_up(&app, &running)]);
    let looks = Cell::new(0);
    let look = async |groups: Vec<&mut Group>| {
        looks.set(looks.get() + 1);
        let answer = async |_: &[Recorded<'_>], _: &Patience| match looks.get() {
            1 => Err(failed()),
            _ => Ok(vec![there(&running, Proof::Gone)]),
        };
        groups::stop_with(answer, answer, no_others, groups, true, each_look()).await;
    };
    let settled = Cell::new(0);

    let settle = |open: OpenTask| {
        assert_eq!(open.groups[0].still_runs(app.id), None);
        settled.set(settled.get() + 1);
    };
    unsaid.look_again_with(look, goes_on, settle).await;

    assert_eq!((looks.get(), settled.get()), (2, 1));
    assert!(running.runs());
}

/// Whoever stops a task does not want its agent to go on. Nobody could say anything of it at that look.
#[tokio::test(start_paused = true)]
async fn what_runs_of_a_task_that_a_person_stopped_meanwhile_is_stopped_once_it_is_proven() {
    let app = App::new();
    let running = Started::in_dir(&app.worktree());
    let unsaid = Unsaid::of_task(&app, vec![made_up(&app, &running)]);
    let looks = Cell::new(0);
    let look = async |groups: Vec<&mut Group>| {
        looks.set(looks.get() + 1);
        assert_eq!(groups.len(), 1);
        if looks.get() < 3 {
            return nobody_says(groups);
        }
        let answer = async |_: &[Recorded<'_>], _: &Patience| Ok(proven(&running));
        groups::stop_with(answer, answer, no_others, groups, true, each_look()).await;
        wait_until_ended(&running);
    };
    let settled_at = Cell::new(None);

    let settle = |open: OpenTask| {
        assert!(running.runs());
        assert!(open.groups[0].still_runs(app.id).is_some());
        assert_eq!(settled_at.replace(Some(looks.get())), None);
    };
    unsaid.look_again_with(look, |_, _| true, settle).await;

    assert_eq!(settled_at.get(), Some(1));
    assert_eq!(looks.get(), 3);
    assert!(!running.runs());
}

/// Everything was said of the first group, and nothing proved it. It ends while nobody can say anything
/// of the other one, so nothing of the task may still run.
#[tokio::test(start_paused = true)]
async fn a_group_that_nothing_proved_can_end_while_its_task_waits_for_the_other_one() {
    let app = App::new();
    let running = [(); 2].map(|()| Started::in_dir(&app.worktree()));
    let groups = running.each_ref().map(|running| made_up(&app, running));
    let unsaid = Unsaid::of_task(&app, groups.into());
    let looks = Cell::new(0);
    let look = async |mut groups: Vec<&mut Group>| {
        looks.set(looks.get() + 1);
        let known = |proof| Members {
            is_all_said: true,
            ..there(&running[0], proof)
        };
        if looks.get() == 1 {
            let answer = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![known(Proof::Unknown)]);
            let first = vec![groups.remove(0)];
            groups::stop_with(answer, answer, no_others, first, true, each_look()).await;
            return nobody_says(groups);
        }
        assert_eq!(groups.len(), 2);
        let answer = async |_: &[Recorded<'_>], _: &Patience| {
            Ok(vec![known(Proof::Gone), known(Proof::Gone)])
        };
        groups::stop_with(answer, answer, no_others, groups, true, each_look()).await;
    };

    let settle = |open: OpenTask| {
        assert_eq!(
            open.groups.iter().find_map(|it| it.still_runs(app.id)),
            None
        );
    };
    unsaid.look_again_with(look, goes_on, settle).await;

    assert_eq!(looks.get(), 2);
}

/// Each task is settled as soon as it can be. The first one is known at the second look, a person stops
/// the second one before the third, and nobody ever says anything of the last one.
#[tokio::test(start_paused = true)]
async fn a_task_waits_for_no_other_one() {
    let app = App::new();
    let running = Started::in_dir(&app.worktree());
    let mut unsaid = Unsaid::default();
    for number in 1..=3 {
        let groups = vec![made_up(&app, &running), made_up(&app, &running)];
        let mut open = Unsaid::of_task(&app, groups).tasks.remove(0);
        open.task.id = TaskId::new(number).unwrap();
        unsaid.tasks.push(open);
    }
    let looks = RefCell::new(Vec::new());
    let look = async |mut groups: Vec<&mut Group>| {
        looks.borrow_mut().push(groups.len());
        // One of the two groups of the first task, then both, and nothing of the others.
        let of_first = match looks.borrow().len() {
            look @ 1..=2 => look,
            _ => 0,
        };
        let known = groups.drain(..of_first).collect();
        let said = || Members {
            is_all_said: true,
            ..there(&running, Proof::Unknown)
        };
        let answer =
            async |all: &[Recorded<'_>], _: &Patience| Ok(all.iter().map(|_| said()).collect());
        groups::stop_with(answer, answer, no_others, known, true, each_look()).await;
        nobody_says(groups);
    };
    let settled = RefCell::new(Vec::new());
    let is_stopped = |project: &ProjectName, id: TaskId| {
        assert_eq!(project.as_str(), "app");
        id.get() == 2 && looks.borrow().len() >= 3
    };

    let settle = |open: OpenTask| {
        let look = looks.borrow().len();
        settled.borrow_mut().push((open.task.id.get(), look));
    };
    unsaid.look_again_with(look, is_stopped, settle).await;

    let looks = looks.borrow();
    // The groups of the one that is known are not looked at anymore, and those of the stopped one are.
    assert_eq!(looks[..4], [6, 6, 4, 4]);
    let expected = [(1, 2), (2, 3), (3, looks.len())];
    assert_eq!(*settled.borrow(), expected);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_asked_if_everything_was_said() {
    let start = Instant::now();
    let look = async |_: Vec<&mut Group>| panic!("nothing is open");
    let settle = |_: OpenTask| panic!("no task waits");
    let unsaid = Unsaid::default();
    unsaid.look_again_with(look, goes_on, settle).await;
    assert_eq!(start.elapsed(), Duration::ZERO);
}

/// Another step of the task can run by the time of the next look.
#[tokio::test]
async fn a_group_of_no_active_task_is_kept_only_if_it_is_open_and_its_start_is_known() {
    let app = App::new();
    let running = Started::in_dir(&app.worktree());
    for (start, is_open, is_kept) in [
        (Some("then"), true, true),
        (Some("then"), false, false),
        (None, true, false),
    ] {
        let leader = running.started("now", start.map(str::to_owned)).leader();
        let of = (app.id, crate::records::task_log::Step::Teardown);
        let group = Group::new(of, leader, Whose::Task(app.id), &app.worktree()).unwrap();
        let mut unsaid = Unsaid::default();
        unsaid.add_if_unmistakable(group, |_| is_open);
        assert_eq!(unsaid.others.len(), usize::from(is_kept), "{start:?}");
    }
}

/// The start of a daemon in which nobody says what runs of the task, whose step is `started`.
async fn starts_unsaid(app: &mut App, started: ProcessGroupStarted) -> Recovered {
    app.store.record_process_group(app.id, started).unwrap();
    recover_without_an_answer(&app.nook).await
}

/// Looks again, and settles each task with the store of the app.
async fn look_again(app: &App, unsaid: Unsaid) -> Vec<TaskState> {
    let settled = RefCell::new(Vec::new());
    let settle = |open: OpenTask| settled.borrow_mut().push(open);
    unsaid.look_again(goes_on, settle).await;
    let project = "app".parse().unwrap();
    let mut store = EventStore::open(&app.nook, &project).unwrap();
    let mut states = Vec::new();
    for open in settled.into_inner() {
        for number in 0..open.groups() {
            open.record_left(number, &mut store).unwrap();
        }
        let settled = open.settle(&app.nook, &mut store, &Environment::default());
        states.push(settled.unwrap().state);
    }
    states
}

/// Nothing says of it that it ended, or that something may run, until somebody knows.
#[tokio::test]
async fn an_active_task_stays_so_until_the_same_daemon_has_looked_again() {
    for state in [Preparing, Running] {
        let mut app = App::preparing();
        if state == Running {
            app.goes(Preparing, Running);
        }
        let running = Started::in_dir(&app.worktree());
        let started = running.recorded(&boot_id().unwrap()).await;

        let Recovered { to_check, unsaid } = starts_unsaid(&mut app, started).await;

        assert_eq!(to_check, []);
        assert_eq!(unsaid.tasks().count(), 1);
        assert_eq!(app.state(), state);
        assert_eq!(app.left(), []);
        assert!(running.runs());

        assert_eq!(look_again(&app, unsaid).await, [Errored]);

        assert_eq!(app.state(), Errored);
        assert_eq!(app.left(), [], "nothing may still run");
        assert!(!running.runs());
        let reason = app.store.task(app.id).unwrap().reason;
        assert!(!reason.contains("may still run"), "{reason}");
    }
}

/// The daemon was killed while it looked again.
#[tokio::test]
async fn the_next_daemon_finds_a_task_that_nobody_could_say_anything_of_as_it_was() {
    let mut app = App::preparing();
    app.goes(Preparing, Running);
    let running = Started::in_dir(&app.worktree());
    let boot = boot_id().unwrap();
    let started = running.recorded(&boot).await;
    drop(starts_unsaid(&mut app, started).await);

    assert_eq!(recover_in(&app.nook, Some(&boot)).await.unwrap(), []);

    assert!(!running.runs());
    assert_eq!(app.state(), Errored);
    assert_eq!(app.left(), []);
}

/// Nothing is stopped then, however often it is looked again.
#[tokio::test]
async fn a_task_does_not_wait_for_an_answer_if_the_boot_is_not_known() {
    let mut app = App::preparing();
    let running = Started::in_dir(&app.worktree());
    let started = running.recorded("now").await;
    app.store.record_process_group(app.id, started).unwrap();

    let says_nothing = async |groups: Vec<&mut Group>| nobody_says(groups);
    let recovered = recover_with(&app.nook, None, says_nothing).await.unwrap();

    assert_eq!(recovered.unsaid.tasks().count(), 0);
    assert!(recovered.unsaid.others.is_empty());
    assert_eq!(app.state(), Errored);
    assert_eq!(app.left().len(), 1);
}

/// The task is over, so its files can go at any moment. Whoever removes them has to know at once.
#[tokio::test]
async fn a_teardown_is_recorded_at_the_start_and_stopped_once_it_is_proven() {
    let mut app = App::new();
    let running = Started::in_dir(&app.worktree());
    let started = running.recorded(&boot_id().unwrap()).await;

    let unsaid = starts_unsaid(&mut app, started).await.unsaid;

    assert_eq!(unsaid.tasks().count(), 0);
    let left = app.left();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, "teardown");

    assert_eq!(look_again(&app, unsaid).await, []);

    assert!(!running.runs());
    assert_eq!(app.left(), left);
}

#[tokio::test]
async fn a_group_of_a_trial_is_stopped_once_it_is_proven_and_its_files_stay() {
    let app = App::new();
    let project = "app".parse().unwrap();
    let trial = app.nook.trial(&project);
    let worktree = app.home.path().join("trial");
    std::fs::create_dir(&worktree).unwrap();
    task_dir::create(&app.nook, &project, Whose::Trial).unwrap();
    let mut store = EventStore::create(&trial, &project).unwrap();
    let mut created = created("HEAD");
    created.worktree.clone_from(&worktree);
    let of_trial = store.create_task(|_| created).unwrap();
    let running = Started::in_dir(&worktree);
    let started = running.recorded(&boot_id().unwrap()).await;
    store.record_process_group(of_trial.id, started).unwrap();
    drop(store);

    let unsaid = recover_without_an_answer(&app.nook).await.unsaid;
    assert!(running.runs());
    assert!(app.nook.trial_left(&project).exists());
    assert_eq!(look_again(&app, unsaid).await, []);

    assert!(!running.runs());
    assert!(app.nook.trial_left(&project).exists());
}

/// The one that is known does not wait for the other one of the same project.
#[tokio::test]
async fn only_the_task_that_nobody_could_say_anything_of_waits() {
    let mut app = App::preparing();
    let mut created = created("nook/2");
    created.worktree = app.home.path().join("worktree-2");
    let second = app.store.create_task(|_| created).unwrap().id;
    let boot = boot_id().unwrap();
    let running = [(); 2].map(|()| Started::in_dir(&app.worktree()));
    for (id, running) in [app.id, second].into_iter().zip(&running) {
        let started = running.recorded(&boot).await;
        app.store.record_process_group(id, started).unwrap();
    }
    let known = app.id;
    let stop = async |groups: Vec<&mut Group>| {
        let (known, silent) = groups.into_iter().partition(|group| group.is_of(known));
        groups::stop(known, true, each_look()).await;
        nobody_says(silent);
    };

    let recovered = recover_with(&app.nook, Some(&boot), stop).await.unwrap();

    let waits: Vec<_> = recovered.unsaid.tasks().map(|open| open.task.id).collect();
    assert_eq!(waits, [second]);
    assert_eq!(app.state(), Errored);
    assert_eq!(app.store.task(second).unwrap().state, Preparing);
    assert_eq!(running.each_ref().map(Started::runs), [false, true]);
}

/// After all that time, it is as before: the task ends, and says that something may still run of it.
#[tokio::test]
async fn a_task_of_which_nobody_can_say_anything_ends_with_what_may_still_run() {
    let mut app = App::preparing();
    for (from, to) in [(Preparing, Running), (Running, Verifying)] {
        app.goes(from, to);
    }
    let running = Started::in_dir(&app.worktree());
    let started = running.recorded(&boot_id().unwrap()).await;
    let unsaid = starts_unsaid(&mut app, started).await.unsaid;
    let look = async |groups: Vec<&mut Group>| nobody_says(groups);
    let settled = RefCell::new(Vec::new());
    let settle = |open: OpenTask| settled.borrow_mut().push(open);
    // Nobody waits for the five minutes.
    tokio::time::pause();
    unsaid.look_again_with(look, goes_on, settle).await;
    tokio::time::resume();

    let open = settled.borrow_mut().remove(0);
    open.record_left(0, &mut app.store).unwrap();
    let environment = Environment::default();
    let ended = open
        .settle(&app.nook, &mut app.store, &environment)
        .unwrap();

    assert_eq!(ended.state, Errored);
    assert!(ended.reason.contains("may still run"), "{}", ended.reason);
    assert_eq!(app.left().len(), 1);
    assert!(running.runs());
}
