//! Running the checks of a task and deciding its verdict (#21).

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_core::Error;
use nook_core::records::config::{self, Config, LoadedConfig, OnFail};
use nook_core::records::status::CheckReport;
use nook_core::records::store::{EventStore, Stores};
use nook_core::records::task::earlier_checks::EarlierChecks;
use nook_core::records::task::{Task, TaskState};
use nook_core::records::transition::Trigger;
use nook_core::repository::project::ProjectName;
use nook_core::repository::task_git::TaskGit;
use nook_core::run::check::{self, CheckRun};
use nook_core::run::refs::GitSettings;
use nook_core::system::environment::Environment;
use nook_core::system::exclusive::Line;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_protocol::event::{
    CheckOutcome, CheckResult, DiffSummary, Event, FileChange, RefsChanged, Signal, SignalKind,
    StateChanged, Subject, TaskCreated,
};
use nook_test_support::{
    TempHome, TestRepo, git, kill_process_group, live_processes_in_group, run_until_stopped,
    system_path, wait_until, waiter,
};

/// Longer than any test should take, so a check that hangs ends with a timeout
/// and fails the test.
const LONG: Duration = Duration::from_secs(60);

struct Fixture {
    _home: TempHome,
    supervisor: Supervisor,
    project: ProjectName,
    stores: Stores,
    store: EventStore,
    task: Task,
    environment: Environment,
    logs: PathBuf,
    diff: PathBuf,
    changes: DiffSummary,
    commit: String,
    git: Arc<TaskGit>,
    settings: Arc<GitSettings>,
    config: LoadedConfig,
}

impl Fixture {
    /// A Verifying task. Its worktree is a repository of its own with one
    /// commit, which ignores the files that the checks of these tests write.
    fn new() -> Self {
        let home = TempHome::new();
        let worktree = home.path().join("worktree");
        let repo = TestRepo::init(&worktree);
        repo.write(".gitignore", "/log\n/ready\n");
        repo.write("tracked", "committed\n");
        repo.commit("the commit to verify");
        repo.git(&["checkout", "-q", "-b", "nook/1"]);
        let commit = repo.git(&["rev-parse", "HEAD"]);
        let git = Arc::new(TaskGit::open(&worktree, home.path().join("index")).unwrap());
        let project: ProjectName = "app".parse().unwrap();
        let stores = Stores::new(NookDir::new(home.nook_dir()));
        let mut store = stores.create(&project).unwrap();
        let mut task = store
            .create_task(|id| {
                let branch = format!("nook/{id}");
                TaskCreated::new(Trigger::Run, branch, worktree, "run".to_owned()).unwrap()
            })
            .unwrap();
        for trigger in [Trigger::PreparationSucceeded, Trigger::AgentSucceeded] {
            let change = StateChanged::new(task.state, trigger, "test".to_owned()).unwrap();
            task = store.change_state(task.id, change).unwrap();
        }
        let logs = home.path().join("logs");
        let diff = home.path().join("task.diff");
        Self {
            _home: home,
            supervisor: Supervisor::with_program(waiter()),
            project,
            stores,
            store,
            task,
            environment: [("PATH", system_path())].into_iter().collect(),
            logs,
            diff,
            changes: DiffSummary {
                base_commit: "ba5e".to_owned(),
                files: vec![FileChange {
                    path: "tracked".to_owned(),
                    is_new: false,
                    added: Some(1),
                    deleted: Some(0),
                }],
            },
            commit,
            settings: Arc::new(GitSettings::read(&git).unwrap()),
            git,
            config: LoadedConfig {
                config: Config {
                    max_parallel: NonZeroUsize::MIN,
                    max_parallel_total: None,
                    max_in_review: None,
                    min_free_disk: 0,
                    wait_for_memory: true,
                    agents: Vec::new(),
                    gates: Vec::new(),
                    protect: Vec::new(),
                    forbid: nook_shell::Rules::default(),
                    risk: Vec::new(),
                    auto_pull_request: true,
                    issue_labels: config::IssueLabels::default(),
                    issue_agent: None,
                    reads_issues: false,
                    retry: config::RetryRule::default(),
                    issue_writing: config::IssueWriting::Off,
                    worktree: config::Worktree {
                        base: None,
                        setup: None,
                        setup_timeout: LONG,
                        copy: Vec::new(),
                        shared: Vec::new(),
                    },
                    teardown: None,
                    reclaim: Vec::new(),
                    take_in_base: true,
                    env: BTreeMap::new(),
                },
                branch: "main".to_owned(),
                config_commit: "the base commit".to_owned(),
            },
        }
    }

    async fn run(&mut self, checks: &[config::Gate]) -> Task {
        self.run_after(checks, &[], false).await
    }

    /// The `number`th check of run 1, which ran `command` on the commit to verify in
    /// the environment of the fixture, with a limit of 1s.
    fn earlier(&self, number: usize, command: &str, outcome: CheckOutcome) -> CheckReport {
        let name = ["first", "second"][number - 1];
        CheckReport {
            step: format!("check-{number}"),
            run: 1,
            command: Some(command.to_owned()),
            result: CheckResult {
                name: name.to_owned(),
                on_fail: OnFail::Fail,
                outcome,
                exit_code: (outcome == CheckOutcome::Passed).then_some(0),
                duration: Duration::from_secs(1),
                commit: self.commit.clone(),
                config_commit: "the base commit".to_owned(),
                env_hash: self.environment.hash().to_string(),
                timeout: Duration::from_secs(1),
                taken_from: None,
                went_on: false,
                ran_no_test: false,
            },
        }
    }

    /// Runs `checks` as run 2, whose log directory is `run-2` in that of the first one,
    /// after the `earlier` checks of run 1. It goes on from run 1 if `goes_on` is true.
    async fn run_after(
        &mut self,
        checks: &[config::Gate],
        earlier: &[CheckReport],
        goes_on: bool,
    ) -> Task {
        let earlier = EarlierChecks {
            counted: earlier,
            interrupted: &[],
        };
        self.run_after_all(checks, earlier, goes_on).await
    }

    /// Like [`run_after`](Self::run_after), also after interrupted checks.
    async fn run_after_all(
        &mut self,
        checks: &[config::Gate],
        earlier: EarlierChecks<'_>,
        goes_on: bool,
    ) -> Task {
        let changed_refs = async { Ok(RefsChanged::default()) };
        self.run_while(checks, earlier, goes_on, changed_refs).await
    }

    /// Like [`run_after_all`](Self::run_after_all), while `changed_refs` runs after the last check.
    async fn run_while(
        &mut self,
        checks: &[config::Gate],
        earlier: EarlierChecks<'_>,
        goes_on: bool,
        changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
    ) -> Task {
        self.config.config.gates = checks.to_vec();
        let (logs, goes_on_from) = if earlier.counted.is_empty() {
            (self.logs.clone(), None)
        } else {
            (self.logs.join("run-2"), goes_on.then_some(1))
        };
        let run = CheckRun {
            task: &self.task,
            project: &self.project,
            config: &self.config,
            prepared: None,
            commit: &self.commit,
            git: &self.git,
            settings: &self.settings,
            environment: &self.environment,
            logs: &logs,
            diff: &self.diff,
            changes: &self.changes,
            earlier,
            task_logs: &self.logs,
            goes_on_from,
            line: &Line::default(),
        };
        let returned = check::run(
            &self.supervisor,
            &mut self.store,
            run,
            changed_refs,
            std::future::pending(),
        )
        .await
        .unwrap();
        assert_eq!(self.store.task(self.task.id).unwrap(), returned);
        returned
    }

    fn results(&self) -> Vec<CheckResult> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::CheckResult(result) => Some(result),
                _ => None,
            })
            .collect()
    }

    fn signals(&self) -> Vec<Signal> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::SignalsFound(found) => Some(found.signals),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// The name, outcome, and exit code of each recorded result.
    fn outcomes(&self) -> Vec<(String, CheckOutcome, Option<i32>)> {
        self.results()
            .into_iter()
            .map(|result| (result.name, result.outcome, result.exit_code))
            .collect()
    }

    /// Asserts that `count` process groups were recorded and that no process of
    /// them is left, and kills what is.
    fn assert_groups_are_gone(&self, count: usize) {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        let pgids: Vec<u32> = events
            .filter_map(|recorded| match recorded.event {
                Event::ProcessGroupStarted(started) => Some(started.pgid),
                _ => None,
            })
            .collect();
        let left: Vec<u32> = pgids
            .iter()
            .flat_map(|&pgid| live_processes_in_group(pgid))
            .collect();
        for &pgid in &pgids {
            kill_process_group(pgid);
        }
        assert_eq!((pgids.len(), left), (count, Vec::new()));
    }

    /// What the checks wrote to the file `log` in the worktree.
    fn log(&self) -> String {
        std::fs::read_to_string(self.task.worktree.join("log")).unwrap()
    }
}

fn check(name: &str, command: &str) -> config::Gate {
    config::Gate {
        name: name.to_owned(),
        command: command.to_owned(),
        timeout: LONG,
        on_fail: OnFail::Fail,
        exclusive: false,
        file: config::ConfigFile::Project,
    }
}

/// A check that sends the task to a person if it does not pass.
fn review(name: &str, command: &str) -> config::Gate {
    config::Gate {
        on_fail: OnFail::Review,
        ..check(name, command)
    }
}

#[tokio::test]
async fn every_check_runs_in_order_even_after_one_fails() {
    let mut fixture = Fixture::new();

    let task = fixture
        .run(&[
            check("first", "echo first >> log"),
            check("second", "echo second >> log; exit 3"),
            check("third", "echo third >> log"),
        ])
        .await;

    assert_eq!(task.state, TaskState::Failed);
    assert!(
        task.reason.contains("\"second\" exited with code 3"),
        "{}",
        task.reason
    );
    assert_eq!(fixture.log(), "first\nsecond\nthird\n");
    assert_eq!(
        fixture.outcomes(),
        [
            ("first".to_owned(), CheckOutcome::Passed, Some(0)),
            ("second".to_owned(), CheckOutcome::Failed, Some(3)),
            ("third".to_owned(), CheckOutcome::Passed, Some(0)),
        ]
    );
}

#[tokio::test]
async fn each_check_is_recorded_as_started_just_before_its_result() {
    let mut fixture = Fixture::new();

    fixture
        .run(&[check("first", "true"), check("second", "exit 1")])
        .await;

    let steps: Vec<String> = fixture
        .store
        .events(fixture.task.id)
        .unwrap()
        .into_iter()
        .filter_map(|recorded| match recorded.event {
            Event::CheckStarted(started) => Some(format!(
                "started {} {} of {}",
                started.name, started.number, started.total
            )),
            Event::CheckResult(result) => Some(format!("ended {}", result.name)),
            _ => None,
        })
        .collect();
    assert_eq!(
        steps,
        [
            "started first 1 of 2",
            "ended first",
            "started second 2 of 2",
            "ended second",
        ]
    );
    assert_eq!(
        fixture.store.task(fixture.task.id).unwrap().running_check,
        None
    );
}

#[tokio::test]
async fn the_names_of_all_checks_are_recorded_once_before_the_first_one_in_their_order() {
    let mut fixture = Fixture::new();

    fixture
        .run(&[
            review("mutants", "true"),
            check("fmt", "exit 1"),
            check("test", "true"),
        ])
        .await;

    let events = fixture.store.events(fixture.task.id).unwrap().into_iter();
    let steps: Vec<String> = events
        .filter_map(|recorded| match recorded.event {
            Event::ChecksPlanned(planned) => {
                let checks = planned.checks.into_iter();
                let names = checks.map(|check| format!("{} {:?}", check.name, check.on_fail));
                Some(names.collect::<Vec<_>>().join(", "))
            }
            Event::CheckStarted(started) => Some(format!("{} starts", started.name)),
            _ => None,
        })
        .collect();
    assert_eq!(
        steps,
        [
            "fmt Fail, test Fail, mutants Review",
            "fmt starts",
            "test starts",
        ]
    );
}

#[tokio::test]
async fn the_task_passes_when_every_check_passes() {
    let mut fixture = Fixture::new();

    let task = fixture
        .run(&[check("a", "true"), check("b", "exit 0")])
        .await;

    assert_eq!(task.state, TaskState::Passed);
}

#[tokio::test]
async fn a_task_that_changed_nothing_needs_review_only_if_every_check_passes() {
    for (command, state, kinds) in [
        (
            "true",
            TaskState::NeedsReview,
            vec![SignalKind::NothingChanged],
        ),
        ("exit 1", TaskState::Failed, vec![]),
    ] {
        let mut fixture = Fixture::new();
        fixture.changes.files.clear();

        let task = fixture.run(&[check("test", command)]).await;

        assert_eq!(task.state, state, "{}", task.reason);
        let found: Vec<SignalKind> = fixture.signals().iter().map(|s| s.kind).collect();
        assert_eq!(found, kinds, "{command}");
    }
}

/// Commits in `worktree` as a person does, without a change.
fn commit_by_hand(worktree: &Path) {
    git(
        worktree,
        &[
            "-c",
            "user.name=Ada",
            "-c",
            "user.email=ada@example.com",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Correct it",
        ],
    );
}

/// Each of these verdicts says something about a commit that the branch is not at anymore.
#[tokio::test]
async fn no_verdict_counts_once_the_branch_has_a_newer_commit() {
    let none_failed = "no gate failed, but ";
    let one_failed = "checks failed: \"test\" exited with code 3, but ";
    for (gate, found) in [
        (check("test", "true"), none_failed),
        (check("test", "exit 3"), one_failed),
        (review("test", "exit 3"), none_failed),
    ] {
        let mut fixture = Fixture::new();
        let worktree = fixture.task.worktree.clone();
        let commits = async {
            commit_by_hand(&worktree);
            Ok(RefsChanged::default())
        };

        let (gates, earlier) = ([gate], EarlierChecks::default());
        let task = { fixture.run_while(&gates, earlier, false, commits) }.await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let (start, moved) = (task.reason.starts_with(found), "nook/1");
        assert!(start && task.reason.contains(moved), "{}", task.reason);
    }
}

/// The run cannot go on after it has recorded the risk, which is the last thing before the verdict of
/// a task that passes, while somebody looks at the channel of the store.
#[tokio::test]
async fn a_task_does_not_pass_if_somebody_commits_right_before_the_verdict() {
    let mut fixture = Fixture::new();
    let (stores, project) = (fixture.stores.clone(), fixture.project.clone());
    let (id, worktree) = (fixture.task.id, fixture.task.worktree.clone());
    let (holds, held) = tokio::sync::oneshot::channel();
    let person = move || {
        let store = stores.open(&project).unwrap();
        let recorded = stores.subscribe();
        let signal = recorded.borrow();
        holds.send(()).unwrap();
        wait_until(LONG, || {
            let events = store.events(id).unwrap();
            let last = events.into_iter().next_back().unwrap().event;
            let is_judged = matches!(last, Event::RiskJudged(_));
            is_judged.then_some(()).ok_or_else(|| format!("{last:?}"))
        });
        commit_by_hand(&worktree);
        drop(signal);
    };
    let changed_refs = async {
        std::thread::spawn(person);
        held.await.unwrap();
        Ok(RefsChanged::default())
    };

    let (gates, earlier) = ([check("test", "true")], EarlierChecks::default());
    let task = { fixture.run_while(&gates, earlier, false, changed_refs) }.await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(
        task.reason.starts_with("no gate failed, but "),
        "{}",
        task.reason
    );
}

#[tokio::test]
async fn a_gate_for_review_does_not_run_if_another_gate_fails_the_task() {
    let mut fixture = Fixture::new();

    let task = fixture
        .run(&[check("test", "exit 1"), review("mutants", "echo ran > log")])
        .await;

    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    assert!(!task.worktree.join("log").exists());
    assert_eq!(
        fixture.outcomes(),
        [("test".to_owned(), CheckOutcome::Failed, Some(1))]
    );
    assert_eq!(fixture.signals(), []);
}

#[tokio::test]
async fn a_gate_for_review_that_does_not_pass_needs_review() {
    let timeout = Duration::from_secs(1);
    let endless = run_until_stopped();
    for (command, state, outcome, detail) in [
        ("exit 0", TaskState::Passed, CheckOutcome::Passed, None),
        (
            "exit 2",
            TaskState::NeedsReview,
            CheckOutcome::Failed,
            Some("the gate \"mutants\" exited with code 2"),
        ),
        (
            &endless,
            TaskState::NeedsReview,
            CheckOutcome::TimedOut,
            Some("the gate \"mutants\" did not finish in 1s"),
        ),
    ] {
        let mut fixture = Fixture::new();
        let mut mutants = review("mutants", command);
        if outcome == CheckOutcome::TimedOut {
            mutants.timeout = timeout;
        }

        let task = fixture.run(&[check("test", "true"), mutants]).await;

        assert_eq!(task.state, state, "{command}: {}", task.reason);
        let expected: Vec<Signal> = detail
            .into_iter()
            .map(|detail| Signal {
                kind: SignalKind::GateNotPassed,
                subject: Some(Subject::Check {
                    name: "mutants".to_owned(),
                }),
                detail: detail.to_owned(),
            })
            .collect();
        assert_eq!(fixture.signals(), expected, "{command}");
        assert_eq!(task.reason, detail.unwrap_or("every check passed"));
        let results = fixture.results();
        let recorded: Vec<_> = results.iter().map(|r| (r.on_fail, r.outcome)).collect();
        assert_eq!(
            recorded,
            [
                (OnFail::Fail, CheckOutcome::Passed),
                (OnFail::Review, outcome)
            ],
            "{command}"
        );
    }
}

#[tokio::test]
async fn every_gate_for_review_runs_after_the_others_even_after_one_fails() {
    let mut fixture = Fixture::new();

    let task = fixture
        .run(&[
            review("first", "echo first >> log; exit 2"),
            check("test", "echo test >> log"),
            review("second", "echo second >> log"),
        ])
        .await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert_eq!(fixture.log(), "test\nfirst\nsecond\n");
    assert_eq!(
        fixture.outcomes(),
        [
            ("test".to_owned(), CheckOutcome::Passed, Some(0)),
            ("first".to_owned(), CheckOutcome::Failed, Some(2)),
            ("second".to_owned(), CheckOutcome::Passed, Some(0)),
        ]
    );
}

#[tokio::test]
async fn a_gate_for_review_that_cannot_be_started_moves_the_task_to_error() {
    let mut fixture = Fixture::new();
    // A directory in place of the log of the second check.
    std::fs::create_dir_all(fixture.logs.join("check-2.stdout")).unwrap();

    let task = fixture
        .run(&[check("test", "true"), review("mutants", "true")])
        .await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("\"mutants\""), "{}", task.reason);
    assert_eq!(fixture.signals(), []);
}

#[tokio::test]
async fn each_check_gets_an_empty_directory_of_its_own_outside_the_worktree() {
    let mut fixture = Fixture::new();
    // What an earlier run left is not seen by the check.
    let earlier = fixture.logs.join("check-1.files");
    std::fs::create_dir_all(earlier.join("old")).unwrap();
    let write = "test -z \"$(ls -A \"$NOOK_CHECK_DIR\")\" && echo x > \"$NOOK_CHECK_DIR/report\"";

    let task = fixture.run(&[check("a", write), check("b", write)]).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    for step in ["check-1", "check-2"] {
        let dir = fixture.logs.join(format!("{step}.files"));
        assert!(!dir.starts_with(&task.worktree));
        assert_eq!(std::fs::read_to_string(dir.join("report")).unwrap(), "x\n");
        assert!(!dir.join("old").exists());
    }
}

#[tokio::test]
async fn a_result_records_what_it_ran_against_and_how_long_it_took() {
    let mut fixture = Fixture::new();

    fixture.run(&[check("slow", "sleep 0.2")]).await;

    let results = fixture.results();
    let duration = results[0].duration;
    assert!(duration >= Duration::from_millis(200), "{duration:?}");
    assert_eq!(
        results,
        [CheckResult {
            name: "slow".to_owned(),
            on_fail: OnFail::Fail,
            outcome: CheckOutcome::Passed,
            exit_code: Some(0),
            duration,
            commit: fixture.commit.clone(),
            config_commit: "the base commit".to_owned(),
            env_hash: fixture.environment.hash().to_string(),
            timeout: LONG,
            taken_from: None,
            went_on: false,
            ran_no_test: false,
        }]
    );
}

/// A person hears of a gate that passed without a test. One that failed is wrong anyway.
#[tokio::test]
async fn only_a_gate_that_passed_can_have_run_no_test() {
    let none = "echo '0 examples, 0 failures'";
    for (command, ran_no_test) in [
        (none.to_owned(), true),
        ("echo '2 examples, 0 failures'".to_owned(), false),
        (format!("{none}; exit 1"), false),
    ] {
        let mut fixture = Fixture::new();
        fixture.run(&[check("test", &command)]).await;
        assert_eq!(fixture.results()[0].ran_no_test, ran_no_test, "{command}");
    }
}

/// What `second` printed about `NOOK_STOPPED_CHECK_DIR`.
const SAYS_WHERE_IT_STOPPED: &str = "echo \"stopped: ${NOOK_STOPPED_CHECK_DIR-unset}\" >> log";

#[tokio::test]
async fn going_on_runs_only_the_check_that_did_not_finish_with_the_files_of_its_run() {
    let mut fixture = Fixture::new();
    let stopped = fixture.logs.join("check-2.files");
    std::fs::create_dir_all(stopped.join("mutants.out")).unwrap();
    let checks = [
        check("first", "echo first >> log"),
        check("second", SAYS_WHERE_IT_STOPPED),
    ];
    let earlier = [
        fixture.earlier(1, "echo first >> log", CheckOutcome::Passed),
        fixture.earlier(2, SAYS_WHERE_IT_STOPPED, CheckOutcome::TimedOut),
    ];

    let task = fixture.run_after(&checks, &earlier, true).await;

    // Passing with more time is no other result of the same check.
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.signals(), []);
    assert_eq!(fixture.log(), format!("stopped: {}\n", stopped.display()));
    let results = fixture.results();
    assert_eq!(results[0], {
        let mut kept = earlier[0].result.clone();
        kept.taken_from = Some(1);
        kept
    });
    assert_eq!(
        (&*results[1].name, results[1].outcome, results[1].timeout),
        ("second", CheckOutcome::Passed, LONG)
    );
    assert_eq!(results[1].taken_from, None);
    // The new run writes its files to a directory of its own.
    assert!(fixture.logs.join("run-2/check-2.files").is_dir());
}

#[tokio::test]
async fn a_check_that_passes_within_the_same_limit_changed_its_result_unless_it_went_on() {
    for left_a_file in [true, false] {
        let mut fixture = Fixture::new();
        let stopped = fixture.logs.join("check-1.files");
        std::fs::create_dir_all(&stopped).unwrap();
        if left_a_file {
            std::fs::write(stopped.join("done"), "half of it").unwrap();
        }
        let mut earlier = fixture.earlier(1, "true", CheckOutcome::TimedOut);
        earlier.result.timeout = LONG;

        let task = fixture
            .run_after(&[check("first", "true")], &[earlier], false)
            .await;

        let results = fixture.results();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].went_on, left_a_file);
        let kinds: Vec<_> = { fixture.signals().into_iter() }
            .map(|signal| signal.kind)
            .collect();
        if left_a_file {
            assert_eq!((task.state, &kinds[..]), (TaskState::Passed, &[][..]));
        } else {
            let changed = [SignalKind::ResultChanged];
            assert_eq!(
                (task.state, &kinds[..]),
                (TaskState::NeedsReview, &changed[..])
            );
        }
    }
}

#[tokio::test]
async fn a_kept_result_has_the_name_and_the_on_fail_that_its_gate_has_now() {
    let mut fixture = Fixture::new();
    let mut renamed = check("unit", "exit 1");
    renamed.on_fail = OnFail::Review;
    let earlier = [
        fixture.earlier(1, "exit 1", CheckOutcome::Failed),
        fixture.earlier(2, "true", CheckOutcome::TimedOut),
    ];

    let checks = [renamed, check("second", "true")];
    let task = fixture.run_after(&checks, &earlier, true).await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let results = fixture.results();
    let kept = &results[1];
    assert_eq!(
        (&*kept.name, kept.on_fail, kept.taken_from),
        ("unit", OnFail::Review, Some(1))
    );
}

#[tokio::test]
async fn only_the_same_check_on_the_same_code_gets_the_files_of_its_stopped_run() {
    type Change = fn(&mut CheckReport);
    let checks = [
        check("first", "true"),
        check("second", SAYS_WHERE_IT_STOPPED),
    ];
    let cases: [(&str, Change, bool); 6] = [
        ("the same", |_| {}, true),
        (
            "another commit",
            |earlier| earlier.result.commit = "c0ffee".to_owned(),
            false,
        ),
        (
            "another environment",
            |earlier| earlier.result.env_hash = "e1".to_owned(),
            false,
        ),
        (
            "another command",
            |earlier| earlier.command = Some("true".to_owned()),
            false,
        ),
        (
            "an unknown command",
            |earlier| earlier.command = None,
            false,
        ),
        (
            "a missing directory",
            |earlier| earlier.step = "check-3".to_owned(),
            false,
        ),
    ];

    for (case, change, gets_files) in cases {
        let mut fixture = Fixture::new();
        let stopped = fixture.logs.join("check-2.files");
        std::fs::create_dir_all(&stopped).unwrap();
        let mut earlier = fixture.earlier(2, SAYS_WHERE_IT_STOPPED, CheckOutcome::TimedOut);
        change(&mut earlier);

        // A recheck without more time gets the files as well.
        fixture.run_after(&checks, &[earlier], false).await;

        let shown = if gets_files {
            stopped.display().to_string()
        } else {
            "unset".to_owned()
        };
        assert_eq!(fixture.log(), format!("stopped: {shown}\n"), "{case}");
    }
}

#[tokio::test]
async fn a_check_that_finished_after_it_was_stopped_does_not_get_the_files() {
    let mut fixture = Fixture::new();
    std::fs::create_dir_all(fixture.logs.join("check-2.files")).unwrap();
    let checks = [
        check("first", "true"),
        check("second", SAYS_WHERE_IT_STOPPED),
    ];
    let timed_out = fixture.earlier(2, SAYS_WHERE_IT_STOPPED, CheckOutcome::TimedOut);
    let passed = CheckReport {
        run: 2,
        ..fixture.earlier(2, SAYS_WHERE_IT_STOPPED, CheckOutcome::Passed)
    };

    // Without more time, a check that finished runs again.
    fixture
        .run_after(&checks, &[timed_out, passed], false)
        .await;

    assert_eq!(fixture.log(), "stopped: unset\n");
    let ran: Vec<_> = { fixture.results().into_iter() }
        .map(|result| result.taken_from)
        .collect();
    assert_eq!(ran, [None, None]);
}

#[tokio::test]
async fn an_interrupted_check_leaves_its_files_and_the_run_before_its_result() {
    let mut fixture = Fixture::new();
    for run in ["", "run-2/"] {
        let files = fixture.logs.join(format!("{run}check-2.files"));
        std::fs::create_dir_all(files).unwrap();
    }
    let checks = [
        check("first", "echo first >> log"),
        check("second", SAYS_WHERE_IT_STOPPED),
    ];
    let counted = [
        fixture.earlier(1, "echo first >> log", CheckOutcome::Passed),
        fixture.earlier(2, SAYS_WHERE_IT_STOPPED, CheckOutcome::TimedOut),
    ];
    // Run 2 had begun with them when the daemon stopped.
    let interrupted = counted.clone().map(|check| CheckReport {
        run: 2,
        step: format!("run-2/{}", check.step),
        ..check
    });
    let earlier = EarlierChecks {
        counted: &counted,
        interrupted: &interrupted,
    };

    fixture.run_after_all(&checks, earlier, true).await;

    let stopped = fixture.logs.join("run-2/check-2.files");
    assert_eq!(fixture.log(), format!("stopped: {}\n", stopped.display()));
    let kept: Vec<_> = { fixture.results().into_iter() }
        .map(|result| result.taken_from)
        .collect();
    assert_eq!(kept, [Some(1), None]);
}

#[tokio::test]
async fn only_a_result_that_counts_ends_the_use_of_the_files_from_before_it() {
    use CheckOutcome::{Failed, Passed, TimedOut};
    /// The run of a check, and how it ended. Only run 4 left no files.
    type Ended = (u32, CheckOutcome, Option<i32>);
    let timed_out = |run| (run, TimedOut, None);
    let passed = |run| (run, Passed, Some(0));
    let cases: [(&[Ended], &[Ended], Option<u32>); 9] = [
        (&[timed_out(1)], &[passed(2)], Some(1)),
        (&[timed_out(1)], &[(2, Failed, Some(1))], Some(1)),
        (&[timed_out(1)], &[(2, Failed, None)], Some(1)),
        (&[timed_out(1)], &[timed_out(4)], Some(1)),
        (&[timed_out(1)], &[timed_out(2), timed_out(3)], Some(3)),
        (&[], &[timed_out(1), passed(1)], Some(1)),
        (&[timed_out(1), passed(2)], &[passed(3)], None),
        (&[timed_out(1), (2, Failed, None)], &[passed(3)], None),
        // The interrupted checks of a run ended before the one that counts.
        (&[passed(2)], &[timed_out(2)], None),
    ];
    let checks = [
        check("first", "true"),
        check("second", SAYS_WHERE_IT_STOPPED),
    ];

    for (counted, interrupted, files_of) in cases {
        for goes_on in [false, true] {
            let mut fixture = Fixture::new();
            let step = |run| match run {
                1 => "check-2".to_owned(),
                run => format!("run-{run}/check-2"),
            };
            let files = |run| fixture.logs.join(format!("{}.files", step(run)));
            for run in [1, 2, 3] {
                std::fs::create_dir_all(files(run)).unwrap();
            }
            let reports = |ended: &[Ended]| -> Vec<CheckReport> {
                let reports = ended.iter().map(|&(run, outcome, exit_code)| {
                    let mut report = fixture.earlier(2, SAYS_WHERE_IT_STOPPED, outcome);
                    report.result.exit_code = exit_code;
                    (report.run, report.step) = (run, step(run));
                    report
                });
                reports.collect()
            };
            let shown = files_of.map(|run| files(run).display().to_string());
            let shown = shown.unwrap_or("unset".to_owned());
            let (before, stopped) = (reports(counted), reports(interrupted));
            let earlier = EarlierChecks {
                counted: &before,
                interrupted: &stopped,
            };

            fixture.run_after_all(&checks, earlier, goes_on).await;

            let case = format!("{counted:?}, {interrupted:?}, goes on: {goes_on}");
            assert_eq!(fixture.log(), format!("stopped: {shown}\n"), "{case}");
        }
    }
}

#[tokio::test]
async fn the_result_of_an_interrupted_check_is_never_kept() {
    let mut fixture = Fixture::new();
    let checks = [check("first", "echo first >> log"), check("second", "true")];
    let earlier = EarlierChecks {
        counted: &[fixture.earlier(2, "true", CheckOutcome::TimedOut)],
        interrupted: &[fixture.earlier(1, "echo first >> log", CheckOutcome::Passed)],
    };

    fixture.run_after_all(&checks, earlier, true).await;

    assert_eq!(fixture.log(), "first\n");
}

#[tokio::test]
async fn a_check_past_its_timeout_is_stopped_and_the_next_one_runs() {
    let mut fixture = Fixture::new();
    let mut slow = check("slow", &format!("{0} & {0}", run_until_stopped()));
    slow.timeout = Duration::from_secs(1);

    let task = fixture.run(&[slow, check("next", "true")]).await;

    assert_eq!(task.state, TaskState::Failed);
    assert!(
        task.reason.contains("\"slow\" did not finish in 1s"),
        "{}",
        task.reason
    );
    assert_eq!(
        fixture.outcomes(),
        [
            ("slow".to_owned(), CheckOutcome::TimedOut, None),
            ("next".to_owned(), CheckOutcome::Passed, Some(0)),
        ]
    );
    fixture.assert_groups_are_gone(2);
}

#[tokio::test]
async fn a_process_that_a_check_leaves_behind_is_stopped() {
    let mut fixture = Fixture::new();

    let leaves = format!("{} &", run_until_stopped());
    let task = fixture.run(&[check("leaves", &leaves)]).await;

    assert_eq!(task.state, TaskState::Passed);
    fixture.assert_groups_are_gone(1);
}

#[tokio::test]
async fn a_check_killed_by_a_signal_fails_without_an_exit_code() {
    let mut fixture = Fixture::new();

    let task = fixture.run(&[check("killed", "kill -KILL $$")]).await;

    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(
        fixture.outcomes(),
        [("killed".to_owned(), CheckOutcome::Failed, None)]
    );
}

#[tokio::test]
async fn a_command_that_the_shell_cannot_find_fails() {
    let mut fixture = Fixture::new();

    let task = fixture.run(&[check("typo", "no-such-command")]).await;

    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(
        fixture.outcomes(),
        [("typo".to_owned(), CheckOutcome::Failed, Some(127))]
    );
}

#[tokio::test]
async fn a_missing_worktree_moves_the_task_to_error() {
    let mut fixture = Fixture::new();
    std::fs::remove_dir_all(&fixture.task.worktree).unwrap();

    let task = fixture.run(&[check("lint", "true")]).await;

    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("\"lint\""), "{}", task.reason);
    assert_eq!(fixture.results(), []);
}

#[tokio::test]
async fn a_check_whose_log_cannot_be_opened_moves_the_task_to_error() {
    let mut fixture = Fixture::new();
    std::fs::write(&fixture.logs, "not a directory").unwrap();

    let task = fixture.run(&[check("lint", "true")]).await;

    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("task log"), "{}", task.reason);
    assert_eq!(fixture.results(), []);
}

/// On Linux, opening `/dev/stdout` opens the log file again, as this check does
/// by its path on every platform.
#[tokio::test]
async fn output_through_a_reopened_log_overwrites_nothing() {
    let mut fixture = Fixture::new();
    let log = fixture.logs.join("check-1.stdout");

    let command = format!("echo one; echo two >> '{}'; echo three", log.display());
    fixture.run(&[check("reopens", &command)]).await;

    assert_eq!(std::fs::read_to_string(log).unwrap(), "one\ntwo\nthree\n");
}

#[tokio::test]
async fn a_check_that_reads_its_input_gets_the_end_of_it() {
    let mut fixture = Fixture::new();

    let task = fixture.run(&[check("reads", "cat > log")]).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.log(), "");
}

#[tokio::test]
async fn a_check_has_the_task_variables() {
    let mut fixture = Fixture::new();

    fixture
        .run(&[check(
            "env",
            "echo $NOOK_TASK_ID $NOOK_PROJECT $NOOK_BRANCH $NOOK_DIFF > log",
        )])
        .await;

    let diff = fixture.diff.display();
    assert_eq!(fixture.log(), format!("1 app nook/1 {diff}\n"));
}

/// The shutdown ends the check, which says nothing about the commit, so the
/// check must not count as failed, or as passed if it exits with code 0.
///
/// No long-running process is forked after `ready`: one that is being forked
/// while the group is signaled can miss `SIGTERM` and run until `SIGKILL`.
#[tokio::test]
async fn a_shutdown_during_a_check_moves_the_task_to_error() {
    for command in [
        format!(": > ready; exec {}", run_until_stopped()),
        format!(
            "trap 'exit 0' TERM; {} & : > ready; wait",
            run_until_stopped()
        ),
    ] {
        let mut fixture = Fixture::new();
        let ready = fixture.task.worktree.join("ready");
        fixture.config.config.gates = vec![check("interrupted", &command)];
        let run = CheckRun {
            task: &fixture.task,
            project: &fixture.project,
            config: &fixture.config,
            prepared: None,
            commit: &fixture.commit,
            git: &fixture.git,
            settings: &fixture.settings,
            environment: &fixture.environment,
            logs: &fixture.logs,
            diff: &fixture.diff,
            changes: &fixture.changes,
            earlier: EarlierChecks::default(),
            task_logs: &fixture.logs,
            goes_on_from: None,
            line: &Line::default(),
        };
        let shutdown = async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            fixture.supervisor.shutdown().await.unwrap();
        };

        let (task, ()) = tokio::join!(
            check::run(
                &fixture.supervisor,
                &mut fixture.store,
                run,
                async { Ok(RefsChanged::default()) },
                std::future::pending()
            ),
            shutdown
        );

        let task = task.unwrap();
        assert_eq!(task.state, TaskState::Error, "{command}: {}", task.reason);
        assert_eq!(fixture.results(), [], "{command}");
    }
}

/// Each command leaves the worktree different from the commit and exits with
/// code 0. The next check would pass or fail on something that no commit has.
#[tokio::test]
async fn a_check_does_not_start_once_an_earlier_one_changed_the_worktree() {
    for (command, change) in [
        ("echo changed > tracked", " M tracked"),
        ("rm tracked", " D tracked"),
        ("echo staged > tracked; git add tracked", " M tracked"),
        ("mkdir new; echo new > new/file", "?? new/file"),
        (
            "git -c user.name=x -c user.email=x commit -q --allow-empty -m x",
            "HEAD is ",
        ),
    ] {
        let mut fixture = Fixture::new();

        let task = fixture
            .run(&[check("changes", command), check("next", "true")])
            .await;

        assert_eq!(task.state, TaskState::Error, "{command}: {}", task.reason);
        assert!(task.reason.contains("\"next\""), "{}", task.reason);
        assert!(task.reason.contains(&fixture.commit), "{}", task.reason);
        assert!(task.reason.contains(change), "{}", task.reason);
        assert_eq!(
            fixture.outcomes(),
            [("changes".to_owned(), CheckOutcome::Passed, Some(0))],
            "{command}"
        );
    }
}

#[tokio::test]
async fn no_check_starts_in_a_worktree_that_does_not_match_the_commit() {
    let mut fixture = Fixture::new();
    std::fs::write(fixture.task.worktree.join("tracked"), "changed\n").unwrap();

    let task = fixture.run(&[check("first", "true")]).await;

    assert_eq!(task.state, TaskState::Error);
    assert_eq!(fixture.results(), []);
}

#[tokio::test]
async fn ignored_and_prepared_files_do_not_keep_a_check_from_starting() {
    let mut fixture = Fixture::new();
    fixture.config.config.worktree.copy = vec!["./config/local.toml".into()];
    fixture.config.config.worktree.shared = vec!["cache".into()];
    let worktree = &fixture.task.worktree;
    std::fs::create_dir(worktree.join("config")).unwrap();
    std::fs::write(worktree.join("config/local.toml"), "copied\n").unwrap();
    std::fs::create_dir(worktree.join("cache")).unwrap();
    std::fs::write(worktree.join("cache/entry"), "built\n").unwrap();
    let untracked = git(worktree, &["status", "--porcelain"]);
    assert_eq!(untracked, "?? cache/\n?? config/");

    let task = fixture
        .run(&[check("writes", "echo ignored > log"), check("next", "true")])
        .await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

#[tokio::test]
async fn an_error_about_many_changes_names_only_some() {
    let mut fixture = Fixture::new();

    let many = "for i in 1 2 3 4 5 6 7 8 9 10 11 12; do : > new-$i; done";
    let task = fixture
        .run(&[check("changes", many), check("next", "true")])
        .await;

    assert!(task.reason.ends_with("and 2 more"), "{}", task.reason);
}
