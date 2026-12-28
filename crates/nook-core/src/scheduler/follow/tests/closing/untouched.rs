//! Tests of what a drop by a rule changes if it does not happen, and that it makes nobody wait.
//! They protect `docs/terminal-ui/closed-pull-requests.md#when-nook-does-not-drop-the-task`.

use tokio::time::timeout;

use super::*;
use crate::Error;
use crate::changes;
use crate::interruption::Interruption;
use crate::protocol::{Response, RulePutOff};
use crate::pull_request::closing::samples::sample_not_dropped;
use crate::scheduler::Controls;
use crate::subscription::{LiveTasks, Subscription};
use crate::terminal;

impl Fixture {
    /// Leaves the file `left` in the worktree of task 1, which a drop commits first.
    pub(in super::super) fn leave_something(&self) {
        fs::write(self.task().worktree.join("left"), "not committed\n").unwrap();
    }

    /// Lets a round try the drop for the label, and checks that it is left to a person because of
    /// `why`, once.
    pub(in super::super) async fn assert_refused(&mut self, why: &str) {
        self.label();
        self.round().await;
        let rules = self.rules().await;
        assert_eq!(rules.len(), 1, "{why}: {}", self.put_off().await);
        assert!(rules[0].contains(why), "{why}: {rules:?}");
        // The label comes first, and then the issue if there is one.
        let refused = refused(&self.details().await);
        assert!(refused[0] && !refused[1..].contains(&true), "{why}");
        assert_eq!(self.put_off().await, "", "{why}");
        let events = self.events();
        self.round().await;
        assert_eq!(self.events(), events, "{why}");
    }

    /// The same, and nothing of the task may have changed.
    pub(in super::super) async fn assert_refused_and_untouched(&mut self, why: &str) {
        let kept = self.kept();
        self.assert_refused(why).await;
        assert_eq!(self.kept(), kept, "{why}");
        self.assert_no_index();
    }

    /// Fails if something is left of trying the commit.
    #[track_caller]
    fn assert_no_index(&self) {
        let index = NookDir::new(self.home.nook_dir()).task_index(&project(), id(1));
        let name = index.file_name().unwrap().to_str().unwrap();
        let files = fs::read_dir(index.parent().unwrap()).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        let left: Vec<_> = names.filter(|file| file.starts_with(name)).collect();
        assert_eq!(left, Vec::<String>::new());
    }

    /// The Git directory of the worktree of task 1.
    pub(super) fn git_dir(&self) -> PathBuf {
        let args = ["rev-parse", "--absolute-git-dir"];
        git(&self.task().worktree, &args).into()
    }

    /// Lets the last run of task 1 look as if it still had to let go of something.
    pub(super) fn keep_the_last_run(&self) {
        let controls = Controls {
            interruption: Interruption::default(),
            terminal: terminal::channel().1,
            changes: changes::Shared::default(),
            takes_slot: true,
            _work: self.scheduler.supervisor().room().work(),
        };
        let mut running = self.scheduler.running();
        let known = &mut running.as_mut().unwrap().controls;
        assert!(known.insert((project(), id(1)), controls).is_none());
    }

    /// Ends what [`Self::keep_the_last_run`] began.
    pub(super) fn end_the_last_run(&self) {
        let mut running = self.scheduler.running();
        let known = &mut running.as_mut().unwrap().controls;
        assert!(known.remove(&(project(), id(1))).is_some());
    }
}

/// Each of these stays as it is until a person does something about it.
#[tokio::test]
async fn what_only_a_person_can_solve_in_the_worktree_is_left_to_one_and_nothing_changes() {
    let cases = [
        ("worktree lock .", "it is locked"),
        ("checkout -qb other", "not on the task's branch"),
        (
            "clone -q --no-hardlinks . nested",
            "is a git repository of its own",
        ),
    ];
    for (command, why) in cases {
        let mut fixture = Fixture::closed().await;
        let worktree = fixture.task().worktree;
        git(&worktree, &command.split(' ').collect::<Vec<_>>());
        fixture.leave_something();
        fixture.assert_refused_and_untouched(why).await;
    }

    let (mut fixture, _) = Fixture::closed_with_an_edited_copy().await;
    fixture.leave_something();
    fixture.label();
    let kept = fixture.kept();
    fixture.round().await;
    assert_eq!(refused(&fixture.details().await), [true, false]);
    assert_eq!(fixture.kept(), kept);
}

/// A drop by a person brings the index up to date.
#[tokio::test]
async fn an_index_from_before_an_update_is_left_to_a_person() {
    let mut fixture = Fixture::closed().await;
    fixture.leave_something();
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    let before = fixture.repo.git(&["rev-parse", "nook/1^"]);
    let note = fixture.git_dir().join("nook-index-is-from");
    fs::write(&note, format!("{before} {head}\n")).unwrap();
    let why = "its index is from before";
    fixture.assert_refused_and_untouched(why).await;
    assert!(note.exists());

    let scheduler = &fixture.scheduler;
    scheduler.drop_task(project(), id(1), None).await.unwrap();
}

/// A drop commits what is there. Half of a merge would look like the work of the task then.
#[tokio::test]
async fn files_of_an_interrupted_merge_are_dropped_neither_by_a_rule_nor_by_a_person() {
    let mut fixture = Fixture::closed().await;
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    let merged = fixture.repo.write("theirs", "theirs\n").commit("merge");
    let note = fixture.git_dir().join("nook-index-is-from");
    fs::write(&note, format!("{head} {merged}\n")).unwrap();
    let worktree = fixture.task().worktree;
    let args = ["ls-files"];
    let file = git(&worktree, &args).lines().next().unwrap().to_owned();
    fs::write(worktree.join(&file), "half").unwrap();
    let why = "was interrupted while Git wrote its files";
    fixture.assert_refused_and_untouched(why).await;

    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;

    let error = dropped.unwrap_err().to_string();
    assert!(error.contains(why), "{error}");
    assert_eq!(fixture.repo.git(&["rev-parse", "nook/1"]), head);
    assert_eq!(fs::read_to_string(worktree.join(&file)).unwrap(), "half");
}

/// Git had written nothing, or a person has cleaned up since.
#[tokio::test]
async fn the_note_of_a_merge_that_left_no_file_does_not_keep_a_task_from_being_dropped() {
    let mut fixture = Fixture::closed().await;
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    let merged = fixture.repo.write("theirs", "theirs\n").commit("merge");
    let note = fixture.git_dir().join("nook-index-is-from");
    fs::write(&note, format!("{head} {merged}\n")).unwrap();
    let worktree = fixture.task().worktree;
    fixture.label();

    fixture.round().await;

    assert!(!worktree.exists(), "{}", fixture.put_off().await);
}

#[tokio::test]
async fn a_worktree_that_git_does_not_know_anymore_is_left_to_a_person() {
    type Breaks = fn(&Fixture, &Path);
    let cases: [(&str, Breaks); 5] = [
        ("no longer a worktree of this repository", |_, worktree| {
            fs::remove_file(worktree.join(".git")).unwrap();
        }),
        ("no longer a worktree of this repository", |_, worktree| {
            fs::write(worktree.join(".git"), "gitdir: nowhere\n").unwrap();
        }),
        ("its branch is gone", |fixture, _| {
            let delete = ["update-ref", "-d", "refs/heads/nook/1"];
            fixture.repo.git(&delete);
        }),
        ("Git no longer knows it as a worktree", |fixture, _| {
            fs::remove_dir_all(fixture.git_dir()).unwrap();
        }),
        ("it is locked", |_, worktree| {
            git(worktree, &["worktree", "lock", "."]);
            fs::remove_dir_all(worktree).unwrap();
        }),
    ];
    for (why, breaks) in cases {
        let mut fixture = Fixture::closed().await;
        breaks(&fixture, &fixture.task().worktree);
        fixture.assert_refused(why).await;
    }
}

/// It is not certain that the repository is gone.
#[tokio::test]
async fn a_worktree_whose_repository_cannot_be_read_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    fixture.leave_something();
    fixture.label();
    let pointer = fixture.task().worktree.join(".git");
    let allow = |mode| fs::set_permissions(&pointer, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    let events = fixture.events();
    fixture.round().await;
    assert_eq!(fixture.events(), events);
    let put_off = fixture.put_off().await;
    assert!(put_off.contains("tries again"), "{put_off}");

    allow(0o600);
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

/// Nook makes the commit, and then Git does not remove the worktree.
#[tokio::test]
async fn a_drop_that_fails_after_the_teardown_began_is_for_a_person_who_hears_of_the_commit() {
    for has_changes in [true, false] {
        let mut fixture = Fixture::closed().await;
        fixture.set_teardown("[ -e HOME/once ] || { touch HOME/once; git worktree lock .; }");
        if has_changes {
            fixture.leave_something();
        }
        let before = fixture.repo.git(&["rev-parse", "nook/1"]);

        fixture
            .assert_refused("the teardown has begun already")
            .await;

        let now = fixture.repo.git(&["rev-parse", "nook/1"]);
        let rules = fixture.rules().await;
        let says = format!(
            "what was not committed is in commit {} on the branch \"nook/1\" now, which no check \
             has seen",
            &now[..12]
        );
        assert_eq!(rules[0].contains(&says), has_changes, "{rules:?}");
        assert_eq!(now != before, has_changes);
        let worktree = fixture.task().worktree;
        assert_eq!(git(&worktree, &["status", "--porcelain"]), "");

        // The person can still do it.
        git(&worktree, &["worktree", "unlock", "."]);
        let scheduler = &fixture.scheduler;
        scheduler.drop_task(project(), id(1), None).await.unwrap();
        assert!(!worktree.exists());
    }
}

/// As with a full disk. Without the record, the next round would run the teardown again, and would
/// not know that the commit is new.
#[tokio::test]
async fn a_refusal_that_cannot_be_recorded_is_told_and_recorded_later_without_another_try() {
    let mut fixture = Fixture::closed().await;
    fixture.set_teardown("echo ran >> HOME/tears; git worktree lock .");
    fixture.leave_something();
    fixture.label();
    fixture.cut_off(1, "not_dropped");
    fixture.round().await;
    // Whoever looks at the task finds the new commit, which is recorded.
    fixture.details().await;
    let events = fixture.events();
    let commit = fixture.repo.git(&["rev-parse", "nook/1"]);
    let says = format!("is in commit {} on the branch", &commit[..12]);
    for _ in 0..2 {
        let put_off = fixture.put_off().await;
        assert!(put_off.contains(&says), "{put_off}");
        assert!(put_off.contains("could not record that yet"), "{put_off}");
        assert!(put_off.contains("cut off"), "{put_off}");
        assert_eq!(fixture.events(), events);
        fixture.round().await;
    }

    fixture.record_everything_again();
    // It is told also if nobody asks for the drop anymore.
    fixture.github.set_pull_request_labels(1, &[]);
    fixture.round().await;

    let rules = fixture.rules().await;
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert!(rules[0].contains(&says), "{rules:?}");
    assert_eq!(refused(&fixture.details().await), [true]);
    assert_eq!(fixture.put_off().await, "");
    fixture.assert_nothing_happens().await;
    let tears = fs::read_to_string(fixture.home.path().join("tears")).unwrap();
    assert_eq!(tears, "ran\n");
}

impl Fixture {
    /// The drop for the label was refused after its commit, and that cannot be recorded. Returns
    /// what names the commit.
    async fn with_an_unrecorded_refusal() -> (Self, String) {
        let mut fixture = Self::closed().await;
        let locks = "[ -e HOME/free ] || git worktree lock .";
        fixture.set_teardown(&format!("echo ran >> HOME/tears; {locks}"));
        fixture.leave_something();
        fixture.label();
        fixture.cut_off(1, "not_dropped");
        fixture.round().await;
        let commit = fixture.repo.git(&["rev-parse", "nook/1"]);
        let says = format!("is in commit {} on the branch", &commit[..12]);
        assert!(fixture.put_off().await.contains(&says));
        (fixture, says)
    }

    /// Checks that the task names the commit now, and that the teardown ran only once.
    async fn assert_recorded_once(&mut self, says: &str) {
        for _ in 0..2 {
            let rules = self.rules().await;
            assert_eq!(rules.len(), 1, "{rules:?}");
            assert!(rules[0].contains(says), "{rules:?}");
            assert_eq!(self.put_off().await, "");
            assert_eq!(self.scheduler.unrecorded_refusals(&project()), []);
            self.round().await;
        }
        let tears = fs::read_to_string(self.home.path().join("tears")).unwrap();
        assert_eq!(tears, "ran\n");
    }
}

/// A conversation can take hours, and then the drop would be tried again.
#[tokio::test]
async fn a_refusal_that_cannot_be_recorded_is_kept_while_somebody_talks_to_the_agent() {
    for is_recorded_meanwhile in [true, false] {
        let (mut fixture, says) = Fixture::with_an_unrecorded_refusal().await;
        let mut live = LiveTasks::default();
        fixture.talk().await;
        fixture.round().await;

        assert_eq!(fixture.task().state, TaskState::Running);
        let put_off = fixture.put_off().await;
        assert!(put_off.contains(&says), "{put_off}");
        // Who follows the project sees the same.
        let mut follows = { fixture.scheduler.subscribe(project(), None) }
            .await
            .unwrap();
        for message in timeout(LONG, follows.next()).await.unwrap().unwrap() {
            live.apply(message);
        }
        let known = live.task(id(1)).unwrap().rule_put_off.clone();
        assert_eq!(known, Some(put_off));

        if is_recorded_meanwhile {
            fixture.record_everything_again();
            fixture.round().await;
            assert_eq!(fixture.rules().await.len(), 1);
        }
        fixture.say("true").await;
        fixture.until_over(1).await;
        if !is_recorded_meanwhile {
            fixture.round().await;
            assert!(fixture.put_off().await.contains(&says));
            fixture.record_everything_again();
            fixture.round().await;
        }
        fixture.assert_recorded_once(&says).await;
    }
}

/// Somebody can begin to talk to the agent before the refusal is recorded for the first time.
#[tokio::test]
async fn a_refusal_is_recorded_also_if_somebody_talks_to_the_agent_by_now() {
    let fixture = Fixture::closed().await;
    fixture.talk().await;
    let left = NotDropped {
        rule: AppliedRule {
            pull_request: 1,
            rule: CloseRule::Label,
            by: None,
            comment: None,
        },
        why: "it is locked".to_owned(),
        refused: true,
        about_close: false,
    };
    let scheduler = &fixture.scheduler;
    scheduler.leave_it(&project(), id(1), left).unwrap();
    assert_eq!(fixture.rules().await.len(), 1);
    fixture.say("true").await;
}

#[tokio::test]
async fn a_refusal_that_cannot_be_recorded_needs_no_answer_of_github_to_be_recorded_later() {
    let (mut fixture, says) = Fixture::with_an_unrecorded_refusal().await;
    fixture.github.fail(Some("no network"));
    fixture.round().await;
    // The next round does not ask GitHub, and this does not wait for the one after it.
    let pace = &fixture.memory.as_ref().unwrap().paces[&project()];
    assert_eq!(pace.pause, 1);
    fixture.record_everything_again();
    fixture.round().await;
    fixture.assert_recorded_once(&says).await;
}

#[tokio::test]
async fn a_refusal_that_cannot_be_recorded_is_forgotten_once_somebody_has_decided() {
    for drops_it in [true, false] {
        let (mut fixture, _) = Fixture::with_an_unrecorded_refusal().await;
        if drops_it {
            git(&fixture.task().worktree, &["worktree", "unlock", "."]);
            fs::write(fixture.home.path().join("free"), "").unwrap();
            let dropped = fixture.scheduler.drop_task(project(), id(1), None);
            dropped.await.unwrap();
        } else {
            fixture.do_it_again().await;
        }
        assert_eq!(fixture.put_off().await, "");
        fixture.round().await;
        assert_eq!(fixture.scheduler.put_offs().borrow().known(), []);
        fixture.record_everything_again();
        fixture.round().await;
        assert_eq!(fixture.rules().await, Vec::<String>::new());
    }
}

/// The project was removed and made again, or it is another one.
#[tokio::test]
async fn a_refusal_that_cannot_be_recorded_is_only_about_that_task_of_that_project() {
    let mut fixture = Fixture::closed().await;
    let other: ProjectName = "other".parse().unwrap();
    let left = NotDropped {
        refused: true,
        ..sample_not_dropped()
    };
    for (project, number) in [(project(), 9), (other.clone(), 1)] {
        fixture.scheduler.change_put_offs(&project, |known| {
            let error = Error::other("the disk is full");
            known
                .about(&project, id(number))
                .refuse(left.clone(), &error);
        });
    }
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
    let known = fixture.scheduler.put_offs().borrow().known();
    assert!(known.contains(&(other, id(1))), "{known:?}");
    assert!(!known.contains(&(project(), id(9))), "{known:?}");
}

/// The commit has what the files are, so it would be nowhere anymore.
#[tokio::test]
async fn what_is_only_staged_leaves_a_drop_by_a_rule_to_a_person_and_nothing_changes() {
    for (name, afterwards) in [
        ("code", Some("mine\n")),
        ("new", Some("x\n")),
        ("new", None),
    ] {
        let mut fixture = Fixture::closed().await;
        let worktree = fixture.task().worktree;
        let file = worktree.join(name);
        fs::write(&file, "only staged\n").unwrap();
        git(&worktree, &["add", name]);
        match afterwards {
            Some(content) => fs::write(&file, content).unwrap(),
            None => fs::remove_file(&file).unwrap(),
        }
        let why = "what is only staged would be lost";
        fixture.assert_refused_and_untouched(why).await;
        let rules = fixture.rules().await;
        assert!(rules[0].ends_with(&format!(":\n{name}")), "{rules:?}");
        let staged = git(&worktree, &["show", &format!(":{name}")]);
        assert_eq!(staged, "only staged");
    }
}

/// The files have it too.
#[tokio::test]
async fn what_is_staged_as_the_files_are_is_in_the_commit_of_a_drop_by_a_rule() {
    let mut fixture = Fixture::closed().await;
    let worktree = fixture.task().worktree;
    fixture.leave_something();
    git(&worktree, &["add", "left"]);
    fs::write(worktree.join("code"), "changed\n").unwrap();
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
    let of_branch = |name: &str| fixture.repo.git(&["show", &format!("nook/1:{name}")]);
    assert_eq!(of_branch("left"), "not committed");
    assert_eq!(of_branch("code"), "changed");
}

/// The next daemon would not know that the teardown has begun.
#[tokio::test]
async fn a_drop_that_the_end_of_the_daemon_cuts_short_is_for_a_person_who_hears_of_the_commit() {
    let mut fixture = Fixture::closed().await;
    let waits = wait_until_exists("HOME/never");
    fixture.set_teardown(&format!("touch HOME/tearing; {waits}"));
    fixture.leave_something();
    fixture.label();
    let scheduler = fixture.scheduler.clone();
    let tearing = fixture.home.path().join("tearing");
    let stop = async {
        let tears = move || wait_until(LONG, || fs::metadata(&tearing));
        spawn_blocking(tears).await.unwrap();
        scheduler.supervisor().shutdown().await.unwrap();
    };
    tokio::join!(fixture.drop_by_the_label(), stop);

    fixture.start_another_daemon();
    fixture.assert_nothing_happens().await;
    let now = fixture.repo.git(&["rev-parse", "nook/1"]);
    let rules = fixture.rules().await;
    assert_eq!(rules.len(), 1, "{rules:?}");
    assert!(rules[0].contains("the teardown has begun already"));
    assert!(rules[0].contains(&now[..12]), "{rules:?}");
    assert!(fixture.task().worktree.exists());
}

/// It could record nothing. The rule still holds, so the next daemon ends what this one began.
#[tokio::test]
async fn a_drop_goes_on_after_the_daemon_was_killed_between_the_commit_and_the_new_state() {
    let mut fixture = Fixture::closed().await;
    fixture.leave_something();
    let worktree = fixture.task().worktree;
    git(&worktree, &["add", "left"]);
    git(&worktree, &["commit", "-qm", "as the drop does"]);
    let commit = fixture.repo.git(&["rev-parse", "nook/1"]);
    fixture.label();

    fixture.start_another_daemon();
    fixture.round().await;

    fixture.assert_dropped(1, BY_LABEL);
    assert_eq!(fixture.repo.git(&["rev-parse", "nook/1"]), commit);
}

/// Nook cannot give the worktree its new index.
#[tokio::test]
async fn a_drop_that_fails_is_only_put_off_as_long_as_there_is_no_commit() {
    let mut fixture = Fixture::closed().await;
    let in_the_way = fixture.git_dir().join("nook-index");
    fs::create_dir(&in_the_way).unwrap();
    fixture.label();
    fixture.assert_put_off("nook-index").await;

    fixture.leave_something();
    fixture.assert_refused("nook-index").await;

    let now = fixture.repo.git(&["rev-parse", "nook/1"]);
    let rules = fixture.rules().await;
    let says = format!("what was not committed is in commit {}", &now[..12]);
    assert!(rules[0].contains(&says), "{rules:?}");
    let left = fixture.repo.git(&["show", "nook/1:left"]);
    assert_eq!(left, "not committed");
}

/// GitHub can take a minute to answer, and that again in each round.
#[tokio::test]
async fn nothing_is_held_that_a_person_waits_for_while_github_is_asked() {
    let fixture = Fixture::closed().await;
    fixture.run("echo other > code").await;
    fixture.until_over(2).await;
    fixture.label();
    fixture.github.hang(true);
    let person = async {
        let hangs = fixture.home.path().join("github/hanging");
        let asked = move || wait_until(LONG, || fs::metadata(&hangs));
        spawn_blocking(asked).await.unwrap();
        let scheduler = &fixture.scheduler;
        assert!(fixture.lock().is_some(), "the project is locked");
        let closing = scheduler.running().as_ref().unwrap().closing.clone();
        assert_eq!(closing, Vec::<ProjectName>::new());
        assert!(Pushing::new(scheduler, &project(), id(1)).is_ok());
        scheduler.drop_task(project(), id(2), None).await.unwrap();
        assert_eq!(fixture.task().state, TaskState::Passed);
        fixture.github.hang(false);
    };
    tokio::join!(fixture.drop_by_the_label(), person);
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_label_that_is_taken_away_during_another_teardown_drops_nothing() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let waits = wait_until_exists("HOME/go");
    fixture.set_teardown(&format!("touch HOME/tearing; {waits}"));
    fixture.run("echo other > code").await;
    fixture.close_on_github().await;
    fixture.leave_something();
    fixture.label();

    let scheduler = fixture.scheduler.clone();
    let other = tokio::spawn(async move { scheduler.drop_task(project(), id(2), None).await });
    let tearing = fixture.home.path().join("tearing");
    let tears = move || wait_until(LONG, || fs::metadata(&tearing));
    spawn_blocking(tears).await.unwrap();
    // The rule does not wait for the end of the other teardown.
    fixture
        .assert_put_off("Nook is making or removing another worktree of the project")
        .await;
    fixture.github.set_pull_request_labels(1, &[]);
    fs::write(fixture.home.path().join("go"), "").unwrap();
    other.await.unwrap().unwrap();

    fixture.assert_nothing_happens().await;
    assert_eq!(fixture.put_off().await, "");
}

#[tokio::test]
async fn a_run_that_is_not_quite_over_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    fixture.leave_something();
    fixture.label();
    fixture.keep_the_last_run();
    // Each round tries it again. A drop that failed twice would leave out the third one.
    for _ in 0..2 {
        fixture
            .assert_put_off("the last run of the task is not over yet")
            .await;
    }

    fixture.end_the_last_run();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

/// No event says it, and the details that are open would never change.
#[tokio::test]
async fn who_follows_the_project_hears_when_a_drop_is_put_off_and_when_that_is_over() {
    let mut fixture = Fixture::closed().await;
    fixture.assert_nothing_happens().await;
    let scheduler = fixture.scheduler.clone();
    let mut follows = scheduler.subscribe(project(), None).await.unwrap();
    let mut live = LiveTasks::default();
    let next = async |follows: &mut Subscription| {
        let messages = timeout(LONG, follows.next()).await;
        messages.expect("nothing is told").unwrap()
    };
    let first = next(&mut follows).await;
    assert!(first.contains(&Response::RulesPutOff { tasks: Vec::new() }));
    let apply = |live: &mut LiveTasks, messages: Vec<Response>| {
        for message in messages {
            live.apply(message);
        }
    };
    apply(&mut live, first);
    fixture.label();
    let lock = fixture.lock();

    // The second round finds the same, and that is not told again.
    let mut put_offs = fixture.scheduler.put_offs();
    for is_told in [true, false] {
        fixture.assert_nothing_happens().await;
        assert_eq!(put_offs.has_changed().unwrap(), is_told);
        put_offs.mark_unchanged();
    }
    let why = fixture.put_off().await;
    let told = |tasks| [Response::RulesPutOff { tasks }];
    let task = id(1);
    let expected = told(vec![RulePutOff {
        task,
        why: why.clone(),
    }]);
    let heard = next(&mut follows).await;
    assert_eq!(heard, expected);
    apply(&mut live, heard);
    let known = |live: &LiveTasks| live.task(task).unwrap().rule_put_off.clone();
    assert_eq!(known(&live), Some(why));

    // A person decides, and that comes before the next round.
    let mut decided = live.clone();
    let mut of_person = live.task(task).unwrap().clone();
    of_person.closing = None;
    decided.apply(Response::Snapshot(crate::protocol::Snapshot {
        seq: 1,
        tasks: vec![of_person],
    }));
    assert_eq!(known(&decided), None);

    drop(lock);
    fixture.github.set_pull_request_labels(1, &[]);
    fixture.assert_nothing_happens().await;
    // This alone wakes a client that waits.
    let heard = next(&mut follows).await;
    assert_eq!(heard, told(Vec::new()));
    apply(&mut live, heard);
    assert_eq!(known(&live), None);
}
