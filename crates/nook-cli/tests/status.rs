//! Tests of `nook status`, through the binary and the daemon that it starts.

mod common;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, UNIX_EPOCH};

use common::StopDaemon;
use nook_core::config::{OnFail, RiskLevel};
use nook_core::event::{
    AgentPrompted, ChangedRepository, CheckOutcome, CheckResult, CheckStarted, CheckWaiting,
    ChecksPlanned, CommitRecorded, Decider, Decision, DiffSummary, Event, FileChange, LeftProcess,
    MatchedRiskRule, MovedTest, OtherTask, Place, PlannedCheck, ProcessesLeft, PullRequest,
    RefChange, Risk, Signal, SignalKind, SignalsFound, StateChanged, Subject, TaskCreated, Verdict,
    WaitsFor, WorktreeCreated,
};
use nook_core::issue::Issue;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::pull_request::{
    Comment, Conflict, JobEnd, JobEnded, Mergeability, PullRequestCheck, PullRequestCheckOutcome,
    PullRequestState, PullRequestStatus, PullRequestUnreachable, Review, ReviewVerdict, Rules,
};
use nook_core::queue::Priority;
use nook_core::reach::{Reach, Reached, RepoGiven, RepoMissing, ReposGiven};
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_core::transition::Trigger;
use nook_test_support::{
    FakeAgent, TempHome, TestRepo, assert_golden, run_until_stopped, stderr_of, stdout_of,
    write_executable,
};
use serde_json::Value;

/// The registered project `app`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    /// The agents of the tasks that the tests record.
    fn configure_agents(&self) {
        let agents = "[[agent]]\nname = \"plain\"\ncommand = \"plain\"\nargs = [\"{prompt}\"]\n\
                      [[agent]]\nname = \"pstack\"\nkind = \"claude-code\"\ncommand = \"claude\"\n\
                      args = [\"--print\", \"--\", \"{prompt}\"]\n";
        self.repo.write_nook_toml(agents);
        self.repo.commit("configure the agents");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            // The pull requests that the tests record are not on GitHub.
            .env("NOOK_FOLLOW_EVERY_MS", "3600000")
            .current_dir(self.repo.path());
        command
    }

    fn nook(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("nook should run")
    }

    /// The standard output of a command that succeeds, with a fixed home
    /// directory in place of the temporary one, and with fixed times.
    fn stdout(&self, args: &[&str]) -> String {
        let output = self.nook(args);
        assert!(output.status.success(), "{}", stderr_of(&output));
        let home = self.home.path().to_str().expect("the path is UTF-8");
        let mut text = stdout_of(&output).replace(home, "/home/dev");
        for (before, time) in [("\"since_ms\": ", "1700000000000"), ("waited ", "5m")] {
            let mut parts = text.split(before);
            let mut fixed = parts.next().unwrap_or_default().to_owned();
            for part in parts {
                let after = part.trim_start_matches(|char: char| char.is_ascii_alphanumeric());
                fixed.extend([before, time, after]);
            }
            text = fixed;
        }
        text
    }

    /// Makes the directory of the worktrees a link to a disk that is not there. So the daemon cannot
    /// tell whether there are any, and says the same before and after it has looked for them.
    fn take_the_worktrees_away(&self) {
        let worktrees = NookDir::new(self.home.nook_dir()).worktrees(&project());
        fs::create_dir_all(worktrees.parent().unwrap()).unwrap();
        symlink(self.home.path().join("none"), worktrees).unwrap();
    }

    /// Records a task as the daemon would have. Call it while the daemon runs:
    /// one that starts ends the active tasks and starts the queued ones.
    fn record(&self, task: Recorded) -> TaskId {
        let nook = NookDir::new(self.home.nook_dir());
        let mut store = EventStore::create(&nook, &project()).expect("the store should open");
        let after = task.after.iter().copied().filter_map(TaskId::new).collect();
        let id = store
            .create_task(|id| {
                let branch = task.branch.map(str::to_owned);
                let branch = branch.unwrap_or_else(|| format!("nook/{id}"));
                TaskCreated {
                    worktree: nook.worktrees(&project()).join(branch.replace('/', "-")),
                    branch,
                    state: task.state,
                    reason: task.reason.to_owned(),
                    prompt: task.request.map(|(_, prompt)| prompt.to_owned()),
                    agent: Some(task.request.map_or("plain", |(agent, _)| agent).to_owned()),
                    scope: Vec::new(),
                    interactive: false,
                    issue: task.issue.clone(),
                    title: None,
                    by_label: false,
                    after,
                    blocked_by: Vec::new(),
                    priority: Priority::Normal,
                    from_file: None,
                    reach: task.reads.as_ref().map(|(reach, _)| reach.clone()),
                    by_lead: None,
                }
            })
            .expect("the task should be created")
            .id;
        go_on(&mut store, id, task.state, task.then);
        record_reads(&mut store, id, task.reads);
        if let Some((agent, _)) = task.request
            && let Some(whole) = task.agent_prompt
        {
            let prompted = AgentPrompted {
                agent: agent.to_owned(),
                prompt: whole.to_owned(),
                anew_because: None,
            };
            store.record_agent_prompt(id, prompted).expect("recorded");
        }
        if let Some(files) = task.files {
            { store.record_worktree_created(id, worktree()) }.expect("recorded");
            let commit = CommitRecorded {
                commit: "c0ffee".to_owned(),
                created: !files.is_empty(),
            };
            store.record_commit(id, commit).expect("recorded");
            let diff = DiffSummary {
                base_commit: "ba5e".to_owned(),
                files,
            };
            store.record_diff_summary(id, diff).expect("recorded");
        }
        if !task.planned.is_empty() {
            { store.record_checks_planned(id, planned(task.planned)) }.expect("recorded");
        }
        record_checks(&mut store, id, task.checks, &task.left);
        if let Some((number, name)) = task.started {
            let started = CheckStarted {
                name: name.to_owned(),
                number,
                total: 4,
            };
            store.record_check_started(id, started).expect("recorded");
        }
        if let Some(waiting) = task.waiting {
            store.record_check_waiting(id, waiting).expect("recorded");
        }
        if let Some(risk) = task.risk {
            store.record_risk(id, risk).expect("recorded");
        }
        if !task.signals.is_empty() {
            let found = SignalsFound {
                signals: task.signals,
            };
            store.record_signals(id, found).expect("recorded");
        }
        if let Some((status, unreachable)) = task.on_github {
            let pull_request = PullRequest {
                number: 40,
                url: "https://github.com/yournook/app/pull/40".to_owned(),
                title: "Fix the login".to_owned(),
                commit: "c0ffee".to_owned(),
            };
            store
                .record_pull_request(id, pull_request.clone())
                .expect("recorded");
            let observed = Event::PullRequestObserved(Box::new(status));
            let unreachable = unreachable.map(Event::PullRequestUnreachable);
            for event in [observed].into_iter().chain(unreachable) {
                { store.record_about_pull_request(id, &pull_request, event) }.expect("recorded");
            }
        }
        if let Some(decision) = task.decision {
            let change = StateChanged::decided(task.state, decision).expect("a valid decision");
            store.change_state(id, change).expect("recorded");
        }
        write_logs(&nook.task_logs(&project(), id), task.steps);
        id
    }

    /// Starts the daemon and records one task in each state.
    fn record_every_state(&self) -> Vec<TaskId> {
        self.stdout(&["daemon", "start"]);
        let tasks = vec![
            Recorded {
                request: Some(("pstack", "fix the login")),
                ..Recorded::new(TaskState::Queued, "waiting for one of 3 slots")
            },
            Recorded {
                steps: &["setup"],
                ..Recorded::new(TaskState::Preparing, "a slot was free")
            },
            Recorded {
                branch: Some("feature/login"),
                request: Some((
                    "pstack",
                    "fix the login\n\n  - keep \"remember me\"\n  - \u{1b}[31mred\n",
                )),
                agent_prompt: Some(
                    "/skill fix the login\n\n  - keep \"remember me\"\n  - \u{1b}[31mred\n",
                ),
                steps: &["setup", "agent"],
                ..Recorded::new(TaskState::Running, "the worktree is ready")
            },
            Recorded {
                files: Some(changed_files()),
                checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
                steps: &["agent", "check-1", "check-2"],
                ..Recorded::new(TaskState::Verifying, "the agent exited with code 0")
            },
            Recorded {
                request: Some(("plain", "explain the login")),
                agent_prompt: Some("explain the login"),
                files: Some(Vec::new()),
                checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
                risk: Some(low_risk()),
                steps: &["agent", "check-1"],
                ..Recorded::new(TaskState::Passed, "every check passed")
            },
            three_checks_failed(),
            Recorded {
                request: ASKED,
                steps: &["setup"],
                ..Recorded::new(
                    TaskState::Error,
                    "setup exited with code 1:\nno \u{1b}[31mlockfile\n",
                )
            },
            Recorded {
                files: Some(changed_files()),
                steps: &["agent"],
                ..Recorded::new(TaskState::Cleaned, "cleaned by the user")
            },
            Recorded {
                files: Some(Vec::new()),
                checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
                signals: signals(),
                steps: &["agent", "check-1"],
                ..Recorded::new(
                    TaskState::NeedsReview,
                    "every check passed, but nothing changed compared to the base commit ba5e",
                )
            },
            decided(Verdict::Approved {
                reason: Some("the empty change is intended".to_owned()),
            }),
            Recorded {
                request: ASKED,
                ..decided(Verdict::Rejected {
                    reason: "not wanted:\n\u{1b}[31mred".to_owned(),
                })
            },
            gate_not_passed(),
            high_risk(),
            needs_the_user_on_github(),
            merged(),
            waits_for(None),
            waits_for(Some("web")),
            third_check(TaskState::Verifying, "the agent exited with code 0"),
            Recorded {
                request: ASKED,
                ..third_check(TaskState::Error, "stopped by the user")
            },
            second_check_failed(),
            left_processes(),
            Recorded {
                // One passed, one was cleaned, and one failed.
                after: &[5, 8, 11],
                ..Recorded::new(TaskState::Waiting, "a task that it needs is not done")
            },
            reads_others(),
        ];
        tasks.into_iter().map(|task| self.record(task)).collect()
    }
}

/// Moves a task from `state` through each of `changes`.
fn go_on(
    store: &mut EventStore,
    id: TaskId,
    mut state: TaskState,
    changes: &[(Trigger, &'static str)],
) {
    for &(trigger, reason) in changes {
        let change = StateChanged::new(state, trigger, reason.to_owned());
        let change = change.expect("a valid change");
        state = store.change_state(id, change).expect("recorded").state;
    }
}

/// Writes an empty log of each of `steps` into `logs`.
fn write_logs(logs: &Path, steps: &[&str]) {
    fs::create_dir_all(logs).expect("the log directory should be created");
    for step in steps {
        for stream in ["stdout", "stderr"] {
            fs::write(logs.join(format!("{step}.{stream}")), "").expect("a log is written");
        }
    }
}

/// Records `checks`, and what they left running by the number of the check.
fn record_checks(
    store: &mut EventStore,
    id: TaskId,
    checks: Vec<CheckResult>,
    left: &[(u32, Vec<LeftProcess>)],
) {
    for (check, number) in checks.into_iter().zip(1..) {
        for (_, processes) in left.iter().filter(|(of, _)| *of == number) {
            let started = CheckStarted {
                name: check.name.clone(),
                number,
                total: 4,
            };
            store.record_check_started(id, started).expect("recorded");
            let left = ProcessesLeft {
                step: format!("check-{number}"),
                processes: processes.clone(),
            };
            store.record_processes_left(id, left).expect("recorded");
        }
        store.record_check(id, check).expect("recorded");
    }
}

/// Records which other projects the agent could read, if any.
fn record_reads(store: &mut EventStore, id: TaskId, reads: Option<(Reach, ReposGiven)>) {
    if let Some((_, repos)) = reads {
        store.record_repos(id, repos).expect("recorded");
    }
}

/// What is recorded about a task.
struct Recorded {
    branch: Option<&'static str>,
    /// The agent and what the user wrote.
    request: Option<(&'static str, &'static str)>,
    agent_prompt: Option<&'static str>,
    issue: Option<Issue>,
    state: TaskState,
    reason: &'static str,
    /// How it goes on from `state`, before anything else is recorded.
    then: &'static [(Trigger, &'static str)],
    files: Option<Vec<FileChange>>,
    /// Every check of the run, or none if its checks did not begin.
    planned: &'static [(&'static str, OnFail)],
    checks: Vec<CheckResult>,
    /// What those left running, by the number of the check.
    left: Vec<(u32, Vec<LeftProcess>)>,
    /// The number and the name of the check that was started after those.
    started: Option<(u32, &'static str)>,
    /// The check that waits after those.
    waiting: Option<CheckWaiting>,
    risk: Option<Risk>,
    signals: Vec<Signal>,
    /// What a person decided. The task is recorded in `state` and then
    /// decided about, so `state` must be Needs review.
    decision: Option<Decision>,
    /// What GitHub says about its pull request, and why it says nothing newer.
    on_github: Option<(PullRequestStatus, Option<PullRequestUnreachable>)>,
    /// The steps that have a log.
    steps: &'static [&'static str],
    /// The tasks that it needs.
    after: &'static [u64],
    /// The projects that its agent can read, and what was there.
    reads: Option<(Reach, ReposGiven)>,
}

impl Recorded {
    fn new(state: TaskState, reason: &'static str) -> Self {
        Self {
            branch: None,
            request: None,
            agent_prompt: None,
            issue: None,
            state,
            reason,
            then: &[],
            files: None,
            planned: &[],
            checks: Vec::new(),
            left: Vec::new(),
            started: None,
            waiting: None,
            risk: None,
            signals: Vec::new(),
            decision: None,
            on_github: None,
            steps: &[],
            after: &[],
            reads: None,
        }
    }
}

/// A task from the lead of a group, whose agent could read one other project and not a second.
fn reads_others() -> Recorded {
    let reached = |label: &str| Reached {
        name: label.parse().expect("the name is valid"),
        label: label.to_owned(),
    };
    let reach = Reach {
        group: Some("shop".parse().expect("the name is valid")),
        projects: ["app", "api", "web"].map(reached).to_vec(),
    };
    let repos = ReposGiven {
        given: vec![RepoGiven {
            project: reached("api"),
            dir: "/home/dev/api".into(),
            commit: Some("c0ffee".to_owned()),
            branch: Some("main".to_owned()),
            is_changed: true,
        }],
        missing: vec![RepoMissing {
            project: reached("web"),
            reason: "it was removed from Nook".to_owned(),
        }],
    };
    Recorded {
        reads: Some((reach, repos)),
        ..Recorded::new(TaskState::Running, "the worktree is ready")
    }
}

fn decided(verdict: Verdict) -> Recorded {
    Recorded {
        files: Some(Vec::new()),
        checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
        signals: signals(),
        decision: Some(decision(verdict)),
        steps: &["agent", "check-1"],
        ..Recorded::new(TaskState::NeedsReview, "every check passed, but")
    }
}

fn needs_the_user_on_github() -> Recorded {
    Recorded {
        files: Some(changed_files()),
        on_github: Some((
            on_github(PullRequestState::Open),
            Some(PullRequestUnreachable {
                last_answer: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
                detail: "gh: Bad \u{1b}[31mGateway (HTTP 502)".to_owned(),
            }),
        )),
        ..Recorded::new(TaskState::Passed, "every check passed")
    }
}

fn planned(checks: &[(&str, OnFail)]) -> ChecksPlanned {
    let checks = checks.iter().map(|&(name, on_fail)| PlannedCheck {
        name: name.to_owned(),
        on_fail,
    });
    ChecksPlanned {
        checks: checks.collect(),
    }
}

/// The request of a task that can be retried. Nook refuses a retry that would tell the agent nothing.
const ASKED: Option<(&str, &str)> = Some(("plain", "fix the login"));

/// Four checks, the last of which tries to control the terminal.
const FOUR: &[(&str, OnFail)] = &[
    ("fmt", OnFail::Fail),
    ("clippy", OnFail::Fail),
    ("test", OnFail::Fail),
    ("\u{1b}[31mmutants", OnFail::Review),
];

/// A task in `state` whose third check was started and has no result.
fn third_check(state: TaskState, reason: &'static str) -> Recorded {
    Recorded {
        files: Some(changed_files()),
        planned: FOUR,
        checks: vec![
            check("fmt", CheckOutcome::Passed, Some(0), 340),
            check("clippy", CheckOutcome::Passed, Some(0), 12_340),
        ],
        started: Some((3, "test")),
        steps: &["agent", "check-1", "check-2", "check-3"],
        ..Recorded::new(state, reason)
    }
}

/// A task whose checks failed in each way in which one can.
fn three_checks_failed() -> Recorded {
    Recorded {
        request: ASKED,
        files: Some(changed_files()),
        checks: vec![
            check("fmt", CheckOutcome::Passed, Some(0), 340),
            check("test", CheckOutcome::Failed, Some(101), 12_340),
            check("lint", CheckOutcome::Failed, None, 50),
            check("e2e", CheckOutcome::TimedOut, None, 600_000),
        ],
        steps: &["setup", "agent", "check-1", "check-2", "check-3", "check-4"],
        ..Recorded::new(
            TaskState::Failed,
            "checks failed: \"test\" exited with code 101, \
             \"lint\" was killed by signal 9, \"e2e\" timed out after 600s",
        )
    }
}

/// A task whose second check failed, so that the one for a review did not run.
fn second_check_failed() -> Recorded {
    Recorded {
        request: ASKED,
        files: Some(changed_files()),
        planned: FOUR,
        checks: vec![
            check("fmt", CheckOutcome::Passed, Some(0), 340),
            check("clippy", CheckOutcome::Failed, Some(101), 12_340),
            check("test", CheckOutcome::Passed, Some(0), 12_340),
        ],
        steps: &["agent", "check-1", "check-2", "check-3"],
        ..Recorded::new(
            TaskState::Failed,
            "checks failed: \"clippy\" exited with code 101",
        )
    }
}

/// A task whose second check waits for that of task 19 of `project`, or of its own one.
fn waits_for(project: Option<&str>) -> Recorded {
    Recorded {
        files: Some(changed_files()),
        planned: &[
            ("fmt", OnFail::Fail),
            ("mutants", OnFail::Review),
            ("coverage", OnFail::Review),
        ],
        checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
        waiting: Some(CheckWaiting {
            name: "mutants".to_owned(),
            number: 2,
            total: 3,
            waits_for: WaitsFor::Task(OtherTask {
                project: project.map(|name| name.parse().expect("the name is valid")),
                task: TaskId::new(19),
            }),
        }),
        steps: &["agent", "check-1"],
        ..Recorded::new(TaskState::Verifying, "the agent exited with code 0")
    }
}

fn left(pid: u32, command: &str) -> LeftProcess {
    LeftProcess {
        pid,
        command: command.to_owned(),
        started: Some("Fri Dec 25 09:01:02 2026".to_owned()),
    }
}

/// A task whose first check left something that Nook could not find, and whose second one
/// left two processes, one of which tries to control the terminal, and maybe a third one.
fn left_processes() -> Recorded {
    Recorded {
        files: Some(changed_files()),
        checks: vec![
            check("fmt", CheckOutcome::Passed, Some(0), 340),
            check("test", CheckOutcome::Passed, Some(0), 12_340),
        ],
        left: vec![
            (1, Vec::new()),
            (
                2,
                vec![
                    left(4242, "java GradleDaemon"),
                    left(97, "node\n\u{1b}[31mred"),
                    // Nook could not tell after a crash that it is of the step.
                    LeftProcess {
                        started: None,
                        ..left(98, "-zsh")
                    },
                ],
            ),
        ],
        steps: &["agent", "check-1", "check-2"],
        ..Recorded::new(TaskState::Passed, "every check passed")
    }
}

fn merged() -> Recorded {
    Recorded {
        files: Some(changed_files()),
        on_github: Some((on_github(PullRequestState::Merged), None)),
        ..Recorded::new(TaskState::Merged, "PR #40")
    }
}

/// A pull request with one of everything that can be said about it.
fn on_github(state: PullRequestState) -> PullRequestStatus {
    let check = |name: &str, outcome, job: Option<u64>| PullRequestCheck {
        name: name.to_owned(),
        alike: None,
        source: None,
        outcome,
        kept: false,
        url: Some("https://github.com/yournook/app/actions/runs/1".to_owned()),
        job,
        log: job.map(|job| {
            PathBuf::from(format!(
                "/home/dev/.nook/projects/app/logs/1/pull-request/{job}.log"
            ))
        }),
        job_end: job.map(|_| JobEnd {
            run: 1,
            how: JobEnded::CutOff,
            step: Some("Run the tests".to_owned()),
            seconds: Some(754),
            cut_off_before: vec![Some(731)],
        }),
    };
    PullRequestStatus {
        state,
        commit: "c0ffee".to_owned(),
        base: "main".into(),
        base_commit: Some("ba5e2".to_owned()),
        mergeability: Mergeability::Conflict(Conflict {
            base_commit: "ba5e2".to_owned(),
            files: Some(vec!["src/login.rs".to_owned()]),
        }),
        checks: vec![
            check("build", PullRequestCheckOutcome::Passed, None),
            check("test", PullRequestCheckOutcome::CutOff, Some(2)),
        ],
        reviews: vec![Review {
            id: "PRR_1".to_owned(),
            author: "mika".to_owned(),
            verdict: ReviewVerdict::ChangesRequested,
            is_answered: false,
        }],
        comments: vec![Comment {
            author: "mika".to_owned(),
            path: Some("src/login.rs".to_owned()),
            line: Some(12),
            body: "Why 3?".to_owned(),
            by_member: true,
        }],
        has_more: false,
        is_draft: false,
        auto_merge: None,
        rules: Rules::Met,
        checks_registered: true,
    }
}

fn worktree() -> WorktreeCreated {
    WorktreeCreated {
        base_commit: "ba5e".to_owned(),
        contains: Vec::new(),
        from_github: None,
    }
}

fn check(name: &str, outcome: CheckOutcome, exit_code: Option<i32>, millis: u64) -> CheckResult {
    CheckResult {
        name: name.to_owned(),
        on_fail: OnFail::Fail,
        outcome,
        exit_code,
        duration: Duration::from_millis(millis),
        commit: "c0ffee".to_owned(),
        config_commit: "c0f1".to_owned(),
        env_hash: "e1".to_owned(),
        timeout: Duration::from_secs(600),
        taken_from: None,
        went_on: false,
    }
}

/// A task in which only a gate with `on_fail = "review"` did not pass.
fn gate_not_passed() -> Recorded {
    Recorded {
        files: Some(changed_files()),
        checks: vec![
            check("fmt", CheckOutcome::Passed, Some(0), 340),
            CheckResult {
                on_fail: OnFail::Review,
                ..check("mutants", CheckOutcome::Failed, Some(2), 61_000)
            },
        ],
        signals: vec![Signal {
            kind: SignalKind::GateNotPassed,
            subject: Some(Subject::Check {
                name: "mutants".to_owned(),
            }),
            detail: "the gate \"mutants\" exited with code 2".to_owned(),
        }],
        steps: &["agent", "check-1", "check-2"],
        ..Recorded::new(
            TaskState::NeedsReview,
            "the gate \"mutants\" exited with code 2",
        )
    }
}

fn low_risk() -> Risk {
    Risk {
        level: RiskLevel::Low,
        rules: Vec::new(),
    }
}

/// A task that two risk rules match, one of them with high risk. The reason of the
/// other one tries to control the terminal.
fn high_risk() -> Recorded {
    let rule = |level, reason: &str, files: &[&str]| MatchedRiskRule {
        level,
        reason: reason.to_owned(),
        files: files.iter().map(|&file| file.to_owned()).collect(),
    };
    Recorded {
        files: Some(changed_files()),
        checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
        risk: Some(Risk {
            level: RiskLevel::High,
            rules: vec![
                rule(RiskLevel::High, "public API", &["src/lib.rs"]),
                rule(
                    RiskLevel::Medium,
                    "\u{1b}[31mred",
                    &["src/lib.rs", "logo.png"],
                ),
            ],
        }),
        signals: vec![Signal {
            kind: SignalKind::HighRisk,
            subject: Some(Subject::File {
                path: "src/lib.rs".to_owned(),
                line: None,
            }),
            detail: "the risk is high because src/lib.rs changed (public API)".to_owned(),
        }],
        steps: &["agent", "check-1"],
        ..Recorded::new(
            TaskState::NeedsReview,
            "every check passed, but the risk is high because src/lib.rs changed (public API)",
        )
    }
}

/// One signal without a subject and one with each subject. The last one has a
/// name that tries to control the terminal.
fn signals() -> Vec<Signal> {
    let signal = |subject, detail: &str| Signal {
        kind: SignalKind::NothingChanged,
        subject,
        detail: detail.to_owned(),
    };
    let file = |line| Subject::File {
        path: "src/lib.rs".to_owned(),
        line,
    };
    vec![
        signal(None, "nothing changed compared to the base commit ba5e"),
        signal(Some(file(None)), "about a file"),
        signal(Some(file(Some(12))), "about a line"),
        signal(
            Some(Subject::MovedTests {
                tests: vec![MovedTest {
                    name: "tests::adds".to_owned(),
                    from: Place {
                        path: "src/lib.rs".to_owned(),
                        line: 12,
                    },
                    to: Place {
                        path: "src/\u{202e}x.rs".to_owned(),
                        line: 7,
                    },
                }],
            }),
            "about a moved test",
        ),
        signal(
            Some(Subject::Check {
                name: "fmt".to_owned(),
            }),
            "about a check",
        ),
        signal(
            Some(Subject::Ref {
                name: "refs/heads/\u{202e}x".to_owned(),
                old: Some("ba5e".to_owned()),
                new: None,
            }),
            "about a ref",
        ),
        signal(
            Some(Subject::Refs {
                refs: vec![
                    RefChange {
                        name: "refs/heads/\u{202e}x".to_owned(),
                        old: Some("ba5e".to_owned()),
                        new: None,
                    },
                    RefChange {
                        name: "refs/tags/v1".to_owned(),
                        old: None,
                        new: Some("c0ffee".to_owned()),
                    },
                ],
            }),
            "about two refs",
        ),
        signal(
            Some(Subject::Repository(ChangedRepository {
                run: 1,
                project: "api".parse().expect("the name is valid"),
                label: "api".to_owned(),
                changed: vec!["branch main".to_owned()],
                more: 2,
                is_complete: true,
            })),
            "about another repository",
        ),
    ]
}

/// A decision about the commit that `Recorded` gives its task.
fn decision(verdict: Verdict) -> Decision {
    Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict,
    }
}

fn changed_files() -> Vec<FileChange> {
    vec![
        FileChange {
            path: "src/lib.rs".to_owned(),
            is_new: false,
            added: Some(10),
            deleted: Some(2),
        },
        FileChange {
            path: "logo.png".to_owned(),
            is_new: true,
            added: None,
            deleted: None,
        },
    ]
}

fn project() -> ProjectName {
    "app".parse().expect("the name is valid")
}

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

#[test]
fn a_database_that_cannot_be_read_stays_as_it_is_and_the_error_says_how_to_go_on() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let nook = NookDir::new(fixture.home.nook_dir());
    let database = nook.database(&project());
    let dir = database.parent().expect("it is in a directory");
    fs::create_dir_all(dir).unwrap();
    fs::write(
        &database,
        "not a database, but a text that is longer than nothing",
    )
    .unwrap();
    let before = fs::read(&database).unwrap();

    let output = fixture.nook(&["status"]);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = stderr_of(&output);
    let advice = format!(
        "to start again without its tasks, run `nook daemon stop` and move away or delete the \
         directory {}; the branches and the pull requests of the tasks stay",
        dir.display()
    );
    assert!(stderr.contains(&advice), "{stderr}");
    assert!(stderr.contains("file is not a database"), "{stderr}");
    assert_eq!(fs::read(&database).unwrap(), before);

    fixture.stdout(&["daemon", "stop"]);
    fs::rename(dir, fixture.home.path().join("away")).unwrap();
    assert!(fixture.stdout(&["status"]).contains("has no tasks"));
}

/// `docs/status-json.md#version` says which change of the JSON needs a new `version`.
#[test]
fn tasks_in_each_state_are_printed_as_text_and_json() {
    let fixture = Fixture::new();
    fixture.configure_agents();
    fixture.take_the_worktrees_away();
    let _stop = StopDaemon(&fixture.home);
    let ids = fixture.record_every_state();

    for (flags, name) in [
        (&[][..], "status.txt"),
        (&["--json"][..], "status-json.txt"),
    ] {
        let mut commands = vec![vec!["status".to_owned()]];
        commands.extend(
            ids.iter()
                .map(|id| vec!["status".to_owned(), id.to_string()]),
        );
        let mut actual = String::new();
        for command in commands {
            let args: Vec<&str> = command
                .iter()
                .map(String::as_str)
                .chain(flags.iter().copied())
                .collect();
            let _ = writeln!(
                actual,
                "$ nook {}\n{}",
                args.join(" "),
                fixture.stdout(&args)
            );
        }
        assert_golden(golden(name), &actual);
    }
}

const JSON_DOCUMENT: &str = concat!(
    include_str!("../../../docs/status-json.md"),
    include_str!("../../../docs/status-json/agent-runs.md"),
    include_str!("../../../docs/status-json/asked.md"),
    include_str!("../../../docs/status-json/by-hand.md"),
    include_str!("../../../docs/status-json/checks.md"),
    include_str!("../../../docs/status-json/conflicts.md"),
    include_str!("../../../docs/status-json/disk.md"),
    include_str!("../../../docs/status-json/issues.md"),
    include_str!("../../../docs/status-json/judgment.md"),
    include_str!("../../../docs/status-json/left-running.md"),
    include_str!("../../../docs/status-json/made-by-setup.md"),
    include_str!("../../../docs/status-json/needs-you.md"),
    include_str!("../../../docs/status-json/next-start.md"),
    include_str!("../../../docs/status-json/pull-request.md"),
    include_str!("../../../docs/status-json/reach.md"),
    include_str!("../../../docs/status-json/turn.md"),
);

#[test]
fn the_documented_json_examples_are_the_real_output() {
    let fixture = Fixture::new();
    fixture.configure_agents();
    fixture.take_the_worktrees_away();
    let _stop = StopDaemon(&fixture.home);
    fixture.stdout(&["daemon", "start"]);
    // The documented project is shown under a name other than its internal one.
    fixture.stdout(&["project", "rename", "Shop API"]);
    fixture.record(Recorded {
        request: Some(("pstack", "Fix the login")),
        agent_prompt: Some("/pstack:poteto-mode Fix the login"),
        issue: Some(Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: "Fix the login".to_owned(),
            body: "It has no limit.".to_owned(),
        }),
        files: Some(changed_files()),
        planned: &[
            ("test", OnFail::Fail),
            ("e2e", OnFail::Fail),
            ("mutants", OnFail::Review),
        ],
        checks: vec![
            check("test", CheckOutcome::Failed, Some(101), 12_340),
            check("e2e", CheckOutcome::TimedOut, None, 600_000),
        ],
        left: vec![(1, vec![left(4242, "java GradleDaemon")])],
        on_github: Some((on_github(PullRequestState::Open), None)),
        steps: &["agent", "check-1", "check-2"],
        then: &[
            (Trigger::PreparationSucceeded, "the worktree is ready"),
            (Trigger::AgentSucceeded, "the agent exited with code 0"),
            (
                Trigger::CheckFailed,
                "checks failed: \"test\" exited with code 101, \"e2e\" timed out after 600s",
            ),
        ],
        ..Recorded::new(TaskState::Preparing, "a slot was free")
    });
    fixture.record(Recorded {
        branch: Some("feature/login"),
        ..Recorded::new(TaskState::Running, "the worktree is ready")
    });

    let examples: Vec<&str> = JSON_DOCUMENT
        .split("```json\n")
        .skip(1)
        .map(|rest| rest.split("```").next().expect("split yields one part"))
        .collect();

    // `pull_request.rs` compares the third one, which is of another command.
    assert_eq!(examples.len(), 3);
    assert_eq!(
        examples[..2],
        [
            fixture.stdout(&["status", "--json"]),
            fixture.stdout(&["status", "1", "--json"]),
        ],
        "update docs/status-json.md#all-tasks and docs/status-json.md#one-task, and see \
         docs/status-json.md#version"
    );
}

fn collect_keys(value: &Value, keys: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                keys.insert(key.clone());
                collect_keys(value, keys);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_keys(item, keys)),
        _ => {}
    }
}

#[test]
fn every_json_field_is_documented() {
    let mut keys = BTreeSet::new();
    for example in JSON_DOCUMENT.split("```json\n").skip(1) {
        let json = example.split("```").next().expect("split yields one part");
        collect_keys(&serde_json::from_str(json).expect("valid JSON"), &mut keys);
    }

    assert!(keys.contains("exit_code"), "{keys:?}");
    for key in keys {
        assert!(
            JSON_DOCUMENT.contains(&format!("`{key}`")),
            "{key} is in an example of docs/status-json.md, and nothing says what it means"
        );
    }
}

#[test]
fn a_failed_task_names_each_failed_check_and_its_logs() {
    let fixture = Fixture::new();
    let agent = FakeAgent::new()
        .write("added", "x\n")
        .write_to(fixture.home.path());
    fixture.repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
         [[gate]]\nname = \"fmt\"\ncommand = \"true\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"echo broken; exit 9\"\n\
         [[gate]]\nname = \"e2e\"\ncommand = \"{}\"\ntimeout = \"1s\"\n",
        agent.path().display(),
        run_until_stopped()
    ));
    fixture.repo.commit("add nook.toml");
    let _stop = StopDaemon(&fixture.home);
    let run = fixture.nook(&["run", "a prompt", "--wait"]);
    assert_eq!(run.status.code(), Some(4), "{}", stderr_of(&run));

    let text = fixture.stdout(&["status", "1"]);
    let json: Value = serde_json::from_slice(&fixture.nook(&["status", "1", "--json"]).stdout)
        .expect("the output is JSON");

    assert!(text.starts_with("task 1 failed\n"), "{text}");
    for (name, outcome) in [
        ("fmt", "passed in "),
        ("test", "failed with exit code 9 after "),
        ("e2e", "did not finish in 1s"),
    ] {
        assert!(
            text.lines().any(|line| line
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|rest| rest.trim_start().starts_with(outcome))),
            "{name}: {text}"
        );
    }
    assert!(text.contains("+1 -0  added\n"), "{text}");
    let log = json["task"]["logs"]
        .as_array()
        .expect("logs is an array")
        .iter()
        .find(|log| log["step"] == json["task"]["checks"][1]["step"])
        .expect("the check has a log");
    let log = log["stdout"].as_str().expect("the path is a string");
    assert_eq!(fs::read_to_string(log).expect("the log exists"), "broken\n");
}

/// Protects `docs/status-json.md#errors`.
#[test]
fn a_task_that_does_not_exist_is_an_error() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    for args in [&["status", "999"][..], &["status", "999", "--json"][..]] {
        let output = fixture.nook(args);

        assert_eq!(output.status.code(), Some(1), "{}", stderr_of(&output));
        assert_eq!(stdout_of(&output), "");
        assert!(
            stderr_of(&output).contains("no task 999"),
            "{}",
            stderr_of(&output)
        );
    }
}

#[test]
fn a_project_without_tasks_says_so() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"app\" has no tasks\n"
    );
}

#[test]
fn an_agent_that_runs_claude_without_a_kind_is_told_what_to_add() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let agent = "[[agent]]\nname = \"main\"\ncommand = \"claude\"\nargs = [\"{prompt}\"]\n";
    fixture.repo.write_nook_toml(agent);
    fixture.repo.commit("add nook.toml");

    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"app\" has no tasks\n\n\
         the agent \"main\" runs \"claude\" and has no `kind`: if that is Claude Code, add kind = \
         \"claude-code\" to its [[agent]] in the nook.toml of the repository, and commit it to \
         the default branch\n"
    );

    let with_kind = format!("{agent}kind = \"claude-code\"\n");
    fixture.repo.write_nook_toml(&with_kind);
    fixture.repo.commit("add the kind");
    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"app\" has no tasks\n"
    );
}

#[test]
fn the_list_starts_no_git_also_when_it_says_what_to_add() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let agent = "[[agent]]\nname = \"main\"\ncommand = \"claude\"\nargs = [\"{prompt}\"]\n";
    fixture.repo.write_nook_toml(agent);
    fixture.repo.commit("add nook.toml");
    // The daemon gets the usual git, so only that of the commands is noted.
    fixture.stdout(&["daemon", "start"]);
    let bin = fixture.home.path().join("bin");
    let noted = fixture.home.path().join("noted");
    let path = std::env::var("PATH").expect("PATH is set");
    let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", noted.display());
    fs::create_dir(&bin).expect("the directory should be created");
    write_executable(&bin.join("git"), &script);

    let mut command = fixture.command(&["status"]);
    command.env("PATH", format!("{}:{path}", bin.display()));
    let output = command.output().expect("nook should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    let list = stdout_of(&output);
    assert!(list.contains("has no `kind`"), "{list}");
    assert!(!noted.exists(), "{:?}", fs::read_to_string(&noted));
}

/// The database that a nook from before #101 wrote, with a passed task, one that
/// ended in an error, and a queued one.
const PHASE_1: &str = include_str!("fixtures/phase-1.sql");

#[test]
fn a_phase_1_database_is_refused_as_it_is_until_its_directory_is_moved_away() {
    let fixture = Fixture::new();
    let agent = "[[agent]]\nname = \"a\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n";
    fixture.repo.write_nook_toml(agent);
    fixture.repo.commit("add nook.toml");
    let nook = NookDir::new(fixture.home.nook_dir());
    let database = nook.database(&project());
    let dir = database.parent().expect("the database is in a directory");
    fs::create_dir_all(dir).expect("the directory should be created");
    let home = fixture.home.path().to_str().expect("the path is UTF-8");
    let old = rusqlite::Connection::open(&database).expect("it should open");
    old.execute_batch(&PHASE_1.replace("{home}", home))
        .expect("the old database should be written");
    drop(old);
    let before = fs::read(&database).expect("it was written");
    let _stop = StopDaemon(&fixture.home);

    for args in [&["status"][..], &["status", "1"], &["run", "do it"]] {
        let refused = fixture.nook(args);
        assert!(!refused.status.success());
        let advice = format!(
            "nook.db was made by an older version of nook, and this one cannot read or convert it; \
             to start again without its tasks, run `nook daemon stop` and move away or delete the \
             directory {}; the branches and the pull requests of the tasks stay",
            dir.display()
        );
        let error = stderr_of(&refused);
        assert!(error.contains(&advice), "{error}");
    }
    // The queued task did not start either.
    let after = fs::read(&database).expect("it is there");
    assert!(after == before, "the database has changed");

    fixture.stdout(&["daemon", "stop"]);
    fs::rename(dir, fixture.home.path().join("old")).expect("it should be moved");
    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"app\" has no tasks\n"
    );

    // The branches of the old tasks are still there.
    fixture.repo.branch("nook/1");
    fixture.stdout(&["run", "do it"]);
    let list = fixture.stdout(&["status"]);
    assert!(list.contains("nook/1-2"), "{list}");
}

#[test]
fn a_project_without_tasks_is_named_by_its_display_name() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.stdout(&["project", "rename", "Shop API"]);

    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"Shop API\" has no tasks\n"
    );
}

#[test]
fn a_display_name_that_another_project_has_is_followed_by_the_folder() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let other = TestRepo::init(fixture.home.path().join("elsewhere/app"));
    other.write("README", "hi").commit("init");
    let init = fixture
        .home
        .command(env!("CARGO_BIN_EXE_nook"))
        .arg("init")
        .current_dir(other.path())
        .output()
        .expect("nook should run");
    assert!(init.status.success(), "{}", stderr_of(&init));

    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"app (/home/dev/repo)\" has no tasks\n"
    );
    // The JSON has the names, not the label.
    let json: Value =
        serde_json::from_str(&fixture.stdout(&["status", "--json"])).expect("the output is JSON");
    assert_eq!(json["project"], "app");
    assert_eq!(json["project_name"], "app");
}
