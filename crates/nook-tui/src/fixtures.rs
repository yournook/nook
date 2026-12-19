//! Tasks and screens for the tests.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_core::commits::TaskCommit;
use nook_core::config::{OnFail, RiskLevel};
use nook_core::event::{
    CheckOutcome, CheckResult, CheckStarted, DiffSummary, FileChange, MatchedRiskRule, Risk,
    Signal, SignalKind, Subject,
};
use nook_core::protocol::Response;
use nook_core::status::{CheckReport, StepLog, TaskDetails, TaskReport};
use nook_core::subscription::{Slots, TaskOverview};
use nook_core::task::{TaskId, TaskState};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use crate::app::{App, Update};
use crate::reader::{Piece, Read, Results, Source};
use crate::text::width;
use crate::theme::Scheme;
use crate::view::draw;

/// Text that is hard to draw, cut, and edit, by the name of its language. Its
/// clusters are of one or several code points and up to 3 columns wide.
pub(crate) const LANGUAGES: [(&str, &str); 9] = [
    ("half-width katakana", "ｶﾞｰﾄﾞを直すﾊﾟｰﾄ, ﾍﾟｰｼﾞとﾀﾞｯｼｭ"),
    (
        "Japanese",
        "検索結果を新しい順に並べ替える。カタカナとＡＢＣも混ざる",
    ),
    (
        "Korean",
        "검색 결과를 최신순으로 정렬하고 필터를 추가합니다",
    ),
    ("Chinese", "按时间倒序排列搜索结果，并添加筛选条件"),
    ("Thai", "เรียงผลการค้นหาที่ใหม่ที่สุดไว้ก่อน และเพิ่มตัวกรองน้ำหนัก"),
    ("Hindi", "खोज के परिणामों को नए क्रम में लगाएँ और फ़िल्टर जोड़ें"),
    (
        "split accents",
        "Cafe\u{301} a\u{300} cre\u{300}me bru\u{302}le\u{301}e, カ\u{3099}ート\u{3099}",
    ),
    (
        "a family",
        "👨\u{200d}👩\u{200d}👧 and 👩\u{200d}👩\u{200d}👦\u{200d}👦👨\u{200d}👩\u{200d}👧 👍🏽",
    ),
    ("flags", "🇯🇵🇰🇷🇹🇭🇮🇳 from 🇯🇵 to 🇫🇷"),
];

/// The time of every drawing in the tests.
pub(crate) fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(500_000)
}

/// A task that has been in its state for `seconds`.
pub(crate) fn task(id: u64, state: TaskState, reason: &str, seconds: u64) -> TaskOverview {
    TaskOverview {
        task: TaskReport {
            id: TaskId::new(id).unwrap(),
            branch: format!("nook/{id}"),
            state,
            reason: reason.to_owned(),
        },
        prompt: Some(format!("Task number {id}\nwith a second line")),
        state_since: now() - Duration::from_secs(seconds),
        previous_state: None,
        running_check: None,
    }
}

pub(crate) fn verifying(id: u64, gate: (u32, u32, &str), seconds: u64) -> TaskOverview {
    TaskOverview {
        running_check: Some(CheckStarted {
            name: gate.2.to_owned(),
            number: gate.0,
            total: gate.1,
        }),
        previous_state: Some(TaskState::Running),
        ..task(id, TaskState::Verifying, "the agent exited", seconds)
    }
}

/// An app that has the `tasks`, as after a snapshot.
pub(crate) fn app(scheme: Scheme, tasks: Vec<TaskOverview>) -> App {
    let mut app = App::new("app", scheme);
    app.daemon(Update::Message(Response::Snapshot { seq: 1, tasks }));
    app.daemon(Update::Message(Response::Slots(Slots {
        max_parallel: std::num::NonZeroUsize::new(4),
        used: 0,
    })));
    app
}

/// Draws the app on a screen of `width` and `height`.
pub(crate) fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(app, now(), frame)).unwrap();
    terminal.backend().buffer().clone()
}

/// The text of the screen, one line per row without the spaces at its end.
pub(crate) fn text(buffer: &Buffer) -> String {
    let mut lines = Vec::new();
    for y in 0..buffer.area.height {
        let mut line = String::new();
        let mut covered = 0;
        for x in 0..buffer.area.width {
            // The cells after a wide character belong to it.
            if covered > 0 {
                covered -= 1;
                continue;
            }
            let symbol = buffer[(x, y)].symbol();
            covered = width(symbol).saturating_sub(1);
            line.push_str(symbol);
        }
        lines.push(line.trim_end().to_owned());
    }
    lines.join("\n")
}

/// The results of `overview`, with nothing recorded but the logs of setup and the
/// agent.
pub(crate) fn results(overview: &TaskOverview) -> Results {
    let details = TaskDetails {
        task: overview.task.clone(),
        worktree: PathBuf::from("/worktree"),
        agent: Some("claude".to_owned()),
        interactive: false,
        prompt: overview.prompt.clone(),
        scope: Vec::new(),
        agent_prompt: overview.prompt.clone(),
        agent_runs: Vec::new(),
        commit: None,
        runs: 1,
        checks: Vec::new(),
        risk: None,
        signals: Vec::new(),
        decision: None,
        diff: None,
        logs: vec![log("setup", "setup", true), log("agent", "agent", true)],
    };
    Results {
        details,
        commits: Ok(Vec::new()),
    }
}

/// `results` of a task whose agent has ended: with commits that have these
/// messages and changes of these files, with the added and the deleted lines.
pub(crate) fn changed(
    mut results: Results,
    messages: &[&str],
    files: &[(&str, Option<(u64, u64)>)],
) -> Results {
    let commits = messages
        .iter()
        .zip(1..)
        .map(|(message, number)| TaskCommit {
            hash: format!("{number:040x}").replace('0', "c"),
            message: (*message).to_owned(),
        });
    results.commits = Ok(commits.collect());
    results.details.commit = Some("c0de".to_owned());
    let files = files.iter().map(|&(path, lines)| FileChange {
        path: path.to_owned(),
        added: lines.map(|(added, _)| added),
        deleted: lines.map(|(_, deleted)| deleted),
    });
    results.details.diff = Some(DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: files.collect(),
    });
    results
}

pub(crate) fn log(step: &str, name: &str, ended: bool) -> StepLog {
    StepLog {
        step: step.to_owned(),
        run: 1,
        name: name.to_owned(),
        ended,
        stdout: PathBuf::from(format!("/logs/{step}.stdout")),
        stderr: PathBuf::from(format!("/logs/{step}.stderr")),
    }
}

/// Adds a check that ended with `code`, and its log.
pub(crate) fn checked(mut results: Results, name: &str, code: i32, on_fail: OnFail) -> Results {
    let step = format!("check-{}", results.details.checks.len() + 1);
    results.details.logs.push(log(&step, name, true));
    results.details.checks.push(CheckReport {
        step,
        run: 1,
        result: CheckResult {
            name: name.to_owned(),
            on_fail,
            outcome: if code == 0 {
                CheckOutcome::Passed
            } else {
                CheckOutcome::Failed
            },
            exit_code: Some(code),
            duration: Duration::from_millis(2300),
            commit: "c0de".to_owned(),
            config_commit: "ba5e".to_owned(),
            env_hash: "hash".to_owned(),
        },
    });
    results
}

pub(crate) fn signal(kind: SignalKind, subject: Option<Subject>, detail: &str) -> Signal {
    Signal {
        kind,
        subject,
        detail: detail.to_owned(),
    }
}

pub(crate) fn file(path: &str) -> Subject {
    Subject::File {
        path: path.to_owned(),
        line: None,
    }
}

/// Opens the details of the selected task of `app` and answers with `results`
/// and with the texts that `read` gives.
pub(crate) fn open(app: &mut App, results: Results, read: &dyn Fn(&Source) -> [String; 2]) {
    app.open_details();
    app.settle_details();
    give_results(app, results);
    answer(app, read);
}

pub(crate) fn give_results(app: &mut App, results: Results) {
    app.read(Read::Results {
        task: results.details.task.id,
        results: Ok(Box::new(results)),
    });
}

/// Does what the reader does for a text that was not read yet.
pub(crate) fn answer(app: &mut App, read: &dyn Fn(&Source) -> [String; 2]) {
    let wanted = app.wanted().expect("the details are open");
    if let Some(source) = &wanted.source {
        let text = read(source).map(|text| Piece {
            restarts: false,
            bytes: text.into_bytes(),
        });
        app.read(Read::Text {
            reading: wanted.reading,
            text: Ok(text),
        });
    }
}

/// A text that names what was asked for, so that a test sees which one it is.
pub(crate) fn named(source: &Source) -> [String; 2] {
    match source {
        Source::File { path, .. } => [
            format!("file {path}\n@@ -1,3 +1,3 @@ fn a\n a line\n-the old line\n+the new line\n"),
            String::new(),
        ],
        Source::Commit { commit, .. } => [
            format!("    commit {}\n\n    {}\n", commit.hash, commit.message),
            String::new(),
        ],
        Source::Log { files } => files
            .each_ref()
            .map(|path| format!("the output in {}\n", path.display())),
    }
}

/// A task that needs a decision for four reasons, with its results.
pub(crate) fn several_signals() -> (TaskOverview, Results) {
    let overview = TaskOverview {
        previous_state: Some(TaskState::Verifying),
        ..task(
            18,
            TaskState::NeedsReview,
            "protected file changed: the tests are protected",
            12 * 60,
        )
    };
    let login = "crates/server/src/authentication/session/login.rs";
    let results = changed(
        results(&overview),
        &["Add the rate limit\n\nFive tries a minute.", "Fix the test"],
        &[
            (login, Some((41, 3))),
            ("assets/logo.png", None),
            ("tests/login.rs", Some((1, 20))),
        ],
    );
    let results = checked(results, "test", 0, OnFail::Fail);
    let mut results = checked(results, "lint", 1, OnFail::Review);
    results.details.risk = Some(Risk {
        level: RiskLevel::High,
        rules: vec![
            MatchedRiskRule {
                level: RiskLevel::High,
                reason: "Signing in".to_owned(),
                files: vec![login.to_owned()],
            },
            MatchedRiskRule {
                level: RiskLevel::Medium,
                reason: "Pictures are seen by users".to_owned(),
                files: vec!["assets/logo.png".to_owned()],
            },
        ],
    });
    let check = Subject::Check {
        name: "lint".to_owned(),
    };
    results.details.signals = vec![
        signal(
            SignalKind::ProtectedFileChanged,
            Some(file("tests/login.rs")),
            "The tests are protected",
        ),
        signal(SignalKind::HighRisk, Some(file(login)), "Signing in"),
        signal(SignalKind::GateNotPassed, Some(check), "lint: exit code 1"),
        signal(SignalKind::NoGate, None, "The task has no gate"),
    ];
    (overview, results)
}
