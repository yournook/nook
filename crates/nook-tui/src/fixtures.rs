//! Tasks and screens for the tests.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_core::activity::Activity;
use nook_core::changes::{Change, ChangesSoFar, Content, FileSoFar};
use nook_core::commits::TaskCommit;
use nook_core::config::{OnFail, RiskLevel};
use nook_core::event::{
    AgentNote, CheckOutcome, CheckResult, CheckStarted, CheckWaiting, DiffSummary,
    Event as Recorded, FileChange, MatchedRiskRule, OtherTask, PullRequest, RecordedEvent, Risk,
    Signal, SignalKind, Subject,
};
use nook_core::fix::{Fault, FaultReport, FixPlan};
use nook_core::issue::{Issue, OpenIssue, OpenIssues};
use nook_core::note::{FORM, LastMessage, NOTE_LEFT};
use nook_core::note_issue::IssueDraft;
use nook_core::project::{DisplayName, Project, ProjectName};
use nook_core::protocol::{Response, SessionOutput, Snapshot, TaskActivity};
use nook_core::pull_request::{
    Comment, Conflict, MergeMethod, MergePlan, MergeTarget, Mergeability, Plan, Problem,
    PullRequestCheck, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    PullRequestUnreachable, Review, ReviewVerdict, Rules, Target,
};
use nook_core::requests::Requests;
use nook_core::status::{
    AgentReport, CheckReport, StepLog, TaskDetails, TaskReport, UnfinishedCheck, UnfinishedState,
};
use nook_core::subscription::{Slots, TaskOverview};
use nook_core::task::{TaskId, TaskState};
use nook_core::terminal::TerminalSize;
use nook_core::transition::transitions;
use nook_core::usage::{Answer as UsageAnswer, Earlier, Finding, Limit, LimitKind, Report, Usage};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{App, Update};
use crate::asker::{Answer, Ask};
use crate::parts::control;
use crate::reader::{Piece, Read, Results, RunningGate, Source};
use crate::session::{Command, What};
use crate::space::Spaces;
use crate::text::{fit_row, width};
use crate::theme::{Depth, Scheme, Theme};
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

/// A prompt that takes two rows in the dialog for a new task.
pub(crate) const LONG_PROMPT: &str = "Show a warning on the billing page when the trial of a \
                                      customer ends in 3 days. Link to docs/billing.md from it.";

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
            waiting_check: None,
            activity: None,
        },
        prompt: Some(format!("Task number {id}\nwith a second line")),
        interactive: false,
        state_since: now() - Duration::from_secs(seconds),
        runs: 1,
        previous_state: None,
        running_check: None,
        commit: match state {
            TaskState::NeedsReview | TaskState::Passed | TaskState::Failed => {
                Some("c0de".to_owned())
            }
            _ => None,
        },
        pull_request: None,
        pull_request_status: None,
        pull_request_unreachable: None,
        push_failed: None,
        issue: None,
        note: None,
    }
}

/// What runs, which has printed nothing for `seconds`.
fn activity(seconds: u64, waits_for_user: bool) -> Activity {
    Activity {
        last_output: Some(now() - Duration::from_secs(seconds)),
        waits_for_user,
    }
}

/// `overview`, in which what runs has printed nothing for `seconds`.
pub(crate) fn quiet_for(mut overview: TaskOverview, seconds: u64) -> TaskOverview {
    overview.task.activity = Some(activity(seconds, false));
    overview
}

/// Task `id` with a conversation of ten minutes, in which it is the user's turn.
pub(crate) fn waits_for_the_user(id: u64) -> TaskOverview {
    let mut overview = task(id, TaskState::Running, "the worktree is ready", 600);
    overview.interactive = true;
    overview.task.activity = Some(activity(240, true));
    overview
}

/// Tells the app that the agent of task `id` printed something `seconds` ago, and
/// whether it waits for the user.
pub(crate) fn act(app: &mut App, id: u64, seconds: u64, waits_for_user: bool) {
    let message = Response::Activity(TaskActivity {
        task: TaskId::new(id).unwrap(),
        activity: activity(seconds, waits_for_user),
    });
    from_daemon(app, Update::Message(message));
}

/// The board of [`like_the_design`] with a conversation about task 18 that waits for the
/// user, an agent that is quiet beside one that is not, and a gate that is quiet.
pub(crate) fn like_the_design_and_quiet() -> Vec<TaskOverview> {
    let (mut tasks, _) = like_the_design();
    // Task 18 has its slot.
    tasks.retain(|overview| overview.task.state != TaskState::Preparing);
    for (id, seconds) in [(19, 60), (20, 5), (21, 240)] {
        by_id(&mut tasks, id).task.activity = Some(activity(seconds, false));
    }
    let talk = by_id(&mut tasks, 18);
    let waits = waits_for_the_user(18);
    (talk.task, talk.interactive) = (waits.task, true);
    (talk.state_since, talk.previous_state) = (waits.state_since, Some(TaskState::NeedsReview));
    talk.runs = 2;
    tasks
}

/// The board of [`like_the_design`], where some tasks of every group ran more than once,
/// with an issue and without one.
pub(crate) fn like_the_design_and_run_again() -> Vec<TaskOverview> {
    let (mut tasks, _) = like_the_design();
    for (id, runs) in [
        (10, 2),
        (12, 2),
        (15, 2),
        (17, 12),
        (19, 3),
        (20, 2),
        (23, 2),
    ] {
        by_id(&mut tasks, id).runs = runs;
    }
    tasks
}

/// A note of an agent, complete and not cut.
pub(crate) fn note(text: &str) -> AgentNote {
    AgentNote {
        text: text.to_owned(),
        is_cut: false,
        is_complete: true,
    }
}

/// Task 11 of [`like_the_design`], whose agent left a note while every gate passed, and
/// its results.
pub(crate) fn with_a_note() -> (TaskOverview, Results) {
    const NOTE: &str = "A retry can hang in the mailer\n\n\
                        If the server closes the connection while send() waits, the loop in \
                        src/mailer.rs never ends. I did not change it, because the task is about \
                        the logger. It needs an issue of its own.";
    let (mut tasks, _) = like_the_design();
    let mut overview = by_id(&mut tasks, 11).clone();
    let detail = format!("{NOTE_LEFT}A retry can hang in the mailer");
    overview.task.state = TaskState::NeedsReview;
    overview.task.reason = format!("every check passed, but {detail}");
    overview.note = Some("A retry can hang in the mailer".to_owned());
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    let run = &mut results.details.agent_runs[0];
    run.note = Some(note(NOTE));
    run.last_message = Some(LastMessage {
        text: format!(
            "The mailer uses the new logger now, and every test passes.\n\n\
             <nook-note>\n{NOTE}\n</nook-note>"
        ),
        is_cut: false,
    });
    let subject = Some(Subject::Note { run: 1 });
    results.details.signals = vec![signal(SignalKind::NoteLeft, subject, &detail)];
    (overview, results)
}

/// What Nook drafts from the note of the first run of `results`, as the daemon does.
pub(crate) fn note_draft(results: &Results) -> IssueDraft {
    let details = &results.details;
    let note = details.agent_runs[0].note.as_ref().expect("a note");
    let (id, branch) = (details.task.id, &details.task.branch);
    IssueDraft {
        run: 1,
        repository: "yournook/app".to_owned(),
        title: note.first_line(),
        body: format!(
            "{}\n\n---\nFrom a note that the agent of Nook task {id} left in run 1, on the \
             branch `{branch}`.\n",
            note.text
        ),
    }
}

/// Gives the open dialog for an issue what Nook drafted, or why it drafted nothing.
#[track_caller]
pub(crate) fn give_draft(app: &mut App, draft: Result<IssueDraft, &str>) {
    let at = app
        .asks
        .iter()
        .position(|ask| matches!(ask, Ask::IssueDraft { .. }));
    let Some(Ask::IssueDraft { form, .. }) = at.map(|at| app.asks.remove(at)) else {
        panic!("no draft was asked for");
    };
    let draft = draft.map(Box::new).map_err(str::to_owned);
    app.answered(Answer::IssueDraft { form, draft });
}

/// The screens of [`with_a_note`], by the name of the picture: the board with its card,
/// its details, the last message of the agent in them, the question before it is
/// approved, and the dialog for an issue from the note.
pub(crate) fn note_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let board = || {
        let (overview, results) = with_a_note();
        let (tasks, _) = like_the_design();
        let mut app = app(scheme, tasks);
        put(&mut app, overview);
        app.spaces.shown_mut().select(results.details.task.id);
        app.settle_details();
        render(&mut app, size.0, size.1);
        (app, results)
    };
    let details = |keys| {
        let (mut app, results) = board();
        open(&mut app, results, &text_like_the_design);
        press_keys(&mut app, keys);
        app
    };
    let (mut issue, results) = board();
    open(&mut issue, results.clone(), &text_like_the_design);
    issue.event(Event::Key(KeyCode::Char('I').into()));
    give_draft(&mut issue, Ok(note_draft(&results)));
    let (mut card, results) = board();
    give_results(&mut card, results);
    vec![
        ("board-note", card),
        ("details-note", details("")),
        // Below the note is the gate.
        ("details-last-message", details("jj")),
        ("approve-note", details("a")),
        ("issue-note", issue),
    ]
}

/// What the daemon has just found out about the usage.
pub(crate) fn found(finding: Finding) -> Usage {
    Usage {
        asking: false,
        answer: Some(UsageAnswer { at: now(), finding }),
    }
}

/// What the daemon says if Claude Code has no plan.
pub(crate) fn no_plan() -> Usage {
    found(Finding::Unavailable {
        reason: "Claude Code reports no limits. That takes a login with a plan, not an API key, \
                 and a recent version of Claude Code."
            .to_owned(),
        earlier: None,
    })
}

/// What the daemon says while it asks Claude Code for the first time.
pub(crate) fn first_try() -> Usage {
    Usage {
        asking: true,
        answer: None,
    }
}

/// What the daemon says if a try has just failed, so long after Claude Code told the
/// numbers of [`usage`].
pub(crate) fn failed_after(age: Duration, shares: [u32; 2]) -> Usage {
    let Some(UsageAnswer {
        finding: Finding::Reported(report),
        ..
    }) = usage(shares).answer
    else {
        unreachable!()
    };
    found(Finding::Unavailable {
        reason: "Claude Code did not answer within 120s.".to_owned(),
        earlier: Some(Earlier {
            at: now() - age,
            report,
        }),
    })
}

/// The usage with these shares of the 5 hours and of the week, which is the active one.
pub(crate) fn usage([five_hours, week]: [u32; 2]) -> Usage {
    let limit = |kind, name: &str, percent, minutes| Limit {
        kind,
        name: name.to_owned(),
        percent,
        resets_at: Some(now() + Duration::from_mins(minutes)),
        is_active: kind == LimitKind::Week,
        is_near: percent >= 80,
    };
    let (session, rest) = (3 * 60 + 41, 32 * 60);
    found(Finding::Reported(Report {
        limits: vec![
            limit(LimitKind::FiveHours, "5 hours", five_hours, session),
            limit(LimitKind::Week, "week", week, rest),
            limit(LimitKind::Other, "week (Fable)", 0, rest),
        ],
        credits: Some(false),
    }))
}

/// The open issues of the pictures in `docs/terminal-ui-design.md`.
pub(crate) fn issues() -> OpenIssues {
    let login = "An attacker can try passwords as fast as the server answers.\n\n\
                 Limit the attempts per email address. The spec in docs/spec/auth.md says 5 attempts.";
    let all = [
        (
            63,
            "CSV files show broken characters in Excel",
            "bug",
            "Accented letters are unreadable when an exported CSV is opened in Excel.\n\
          Add a BOM, or let the user choose the encoding.",
        ),
        (
            61,
            "Search ignores accents",
            "bug",
            "Both spellings should find both names.",
        ),
        (
            60,
            "Send a receipt after a payment",
            "feature",
            "Customers ask for a receipt by email.",
        ),
        (
            58,
            "The sidebar jumps when a message arrives",
            "bug",
            "The list scrolls to the top.",
        ),
        (
            57,
            "Support login with a passkey",
            "feature",
            "Offer it next to the password.",
        ),
        (
            55,
            "Crash when the config file is empty",
            "bug",
            "The program stops at the start.",
        ),
        (52, "Login has no rate limit", "security", login),
        (
            49,
            "Export the customer list as CSV",
            "feature",
            "Names can contain commas.",
        ),
        (
            47,
            "Delete accounts that were never confirmed",
            "privacy",
            "After 30 days.",
        ),
    ];
    let issues = all.map(|(number, title, label, body)| OpenIssue {
        issue: Issue {
            number,
            url: format!("https://github.com/yournook/app/issues/{number}"),
            title: title.to_owned(),
            body: body.to_owned(),
        },
        labels: vec![label.to_owned()],
    });
    OpenIssues {
        issues: issues.to_vec(),
        has_more: false,
    }
}

/// The issue with `number` of [`issues`].
pub(crate) fn issue(number: u64) -> Issue {
    let mut all = issues().issues.into_iter().map(|open| open.issue);
    all.find(|issue| issue.number == number).unwrap()
}

/// The pull request 40 of task `id`, which has the commit of [`task`].
pub(crate) fn pull_request(id: u64) -> PullRequest {
    PullRequest {
        number: 40,
        url: "https://github.com/yournook/app/pull/40".to_owned(),
        title: format!("Task number {id}"),
        commit: "c0de".to_owned(),
    }
}

/// What GitHub says of pull request 40 when nothing is wrong with it: open, on the
/// commit of [`task`], into `main`, and no check, review, or comment yet.
pub(crate) fn github() -> PullRequestStatus {
    PullRequestStatus {
        state: PullRequestState::Open,
        commit: "c0de".to_owned(),
        base: "main".to_owned(),
        base_commit: Some("ba5e".to_owned()),
        mergeability: Mergeability::Clean,
        checks: Vec::new(),
        reviews: Vec::new(),
        comments: Vec::new(),
        has_more: false,
        is_draft: false,
        rules: Rules::Met,
        checks_registered: true,
    }
}

/// What GitHub says of pull request 40 after somebody else pushed a commit to it, whose
/// check passed and which was approved.
pub(crate) fn other_commits() -> PullRequestStatus {
    let theirs = PullRequestStatus {
        commit: "f00d".to_owned(),
        ..github()
    };
    let passed = with_check(theirs, "test", PullRequestCheckOutcome::Passed);
    with_review(passed, "mika", ReviewVerdict::Approved, false)
}

/// `status` with a check of this `outcome`.
pub(crate) fn with_check(
    mut status: PullRequestStatus,
    name: &str,
    outcome: PullRequestCheckOutcome,
) -> PullRequestStatus {
    status.checks.push(PullRequestCheck {
        name: name.to_owned(),
        outcome,
        url: None,
        job: None,
        log: None,
    });
    status
}

/// `status` with the log of the check `name`.
pub(crate) fn with_log(mut status: PullRequestStatus, name: &str) -> PullRequestStatus {
    for check in status.checks.iter_mut().filter(|check| check.name == name) {
        check.log = Some(PathBuf::from(format!("/logs/pull-request/{name}.log")));
    }
    status
}

/// `status` with the review of `author`.
pub(crate) fn with_review(
    mut status: PullRequestStatus,
    author: &str,
    verdict: ReviewVerdict,
    is_answered: bool,
) -> PullRequestStatus {
    status.reviews.push(Review {
        id: format!("review-{}", status.reviews.len() + 1),
        author: author.to_owned(),
        verdict,
        is_answered,
    });
    status
}

/// `status` with a comment of `author`, on the line of a file if `place` is given.
pub(crate) fn with_comment(
    mut status: PullRequestStatus,
    author: &str,
    place: Option<(&str, u64)>,
    body: &str,
) -> PullRequestStatus {
    status.comments.push(Comment {
        author: author.to_owned(),
        path: place.map(|(path, _)| path.to_owned()),
        line: place.map(|(_, line)| line),
        body: body.to_owned(),
        by_member: true,
    });
    status
}

/// `status` of a pull request that conflicts with its base, in these files if they
/// are known.
pub(crate) fn conflicting(
    mut status: PullRequestStatus,
    files: Option<&[&str]>,
) -> PullRequestStatus {
    status.mergeability = Mergeability::Conflict(Conflict {
        base_commit: "ba5e".to_owned(),
        files: files.map(|files| files.iter().map(|file| (*file).to_owned()).collect()),
    });
    status
}

/// `status` of a pull request in `state`.
pub(crate) fn in_state(
    mut status: PullRequestStatus,
    state: PullRequestState,
) -> PullRequestStatus {
    status.state = state;
    status
}

/// A Passed task with pull request 40, about which GitHub said `status` last.
pub(crate) fn with_status(id: u64, status: PullRequestStatus, seconds: u64) -> TaskOverview {
    TaskOverview {
        previous_state: Some(TaskState::Verifying),
        pull_request: Some(pull_request(id)),
        pull_request_status: Some(status),
        ..task(id, TaskState::Passed, "every check passed", seconds)
    }
}

/// Tells the app that GitHub said `status` of the pull request of task `id`, as an
/// event of the subscription does.
pub(crate) fn observe(app: &mut App, id: u64, status: PullRequestStatus) {
    let event = Recorded::PullRequestObserved(Box::new(status));
    happened(app, id, event);
}

/// Tells the app that GitHub has not answered for `seconds`, the last time at `now`.
pub(crate) fn lose_github(app: &mut App, id: u64, seconds: u64) {
    let last_answer = now() - Duration::from_secs(seconds);
    let detail = "gh: could not resolve host".to_owned();
    let event = Recorded::PullRequestUnreachable(PullRequestUnreachable {
        last_answer,
        detail,
    });
    happened(app, id, event);
}

/// Tells the app that `event` was recorded for task `id`.
fn happened(app: &mut App, id: u64, event: Recorded) {
    let recorded = RecordedEvent {
        seq: 100,
        task: TaskId::new(id).unwrap(),
        recorded_at: now(),
        event,
    };
    from_daemon(app, Update::Message(Response::Event(Box::new(recorded))));
}

/// `overview` after GitHub has not answered for `seconds`, the last time at `now`.
pub(crate) fn unreachable_for(mut overview: TaskOverview, seconds: u64) -> TaskOverview {
    overview.pull_request_unreachable = Some(PullRequestUnreachable {
        last_answer: now() - Duration::from_secs(seconds),
        detail: "gh: could not resolve host".to_owned(),
    });
    overview
}

/// What the daemon would do for the pull request of task `id`, into the open one
/// with the number `open` if there is one.
pub(crate) fn plan(id: u64, open: Option<u64>) -> Box<Plan> {
    Box::new(Plan {
        target: Target {
            repository: "yournook/app".to_owned(),
            base: "main".to_owned(),
            commit: "c0de".to_owned(),
            pull_request: open,
        },
        branch: format!("nook/{id}"),
        commits: 2,
        from_base: 0,
        title: "Use the new logger in the mailer".to_owned(),
        body: "Use the new logger in the mailer.\n\nKeep the messages as they are.\n\n\
               Checked by Nook:\n\n\
               - gates: ✓ format ✓ lint ✓ test ✓ mutation\n\
               - approved: nothing needed a person\n"
            .to_owned(),
    })
}

/// What a merge of pull request 40 would be, with every method.
pub(crate) fn merge_plan() -> Box<MergePlan> {
    Box::new(MergePlan {
        target: MergeTarget {
            repository: "yournook/app".to_owned(),
            number: 40,
            base: "main".to_owned(),
            commit: "c0de".to_owned(),
        },
        title: "Use the new logger in the mailer".to_owned(),
        checks: 3,
        reviews: with_review(github(), "mika", ReviewVerdict::Approved, false).reviews,
        methods: vec![MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase],
    })
}

/// What would be fixed of the chosen task, as the daemon finds it.
pub(crate) fn fix_plan(app: &App) -> FixPlan {
    let overview = app
        .current()
        .and_then(|id| app.spaces.shown().live.task(id));
    let overview = overview.expect("a task is chosen");
    let report = |fault: Fault, details: &[&str]| FaultReport {
        fault,
        details: details.iter().map(|&line| line.to_owned()).collect(),
    };
    let said = ["mika: The limit has to stay configurable."];
    let mut faults = Vec::new();
    if overview.task.state == TaskState::Failed {
        let gate = Fault::GateNotPassed {
            name: "test".to_owned(),
        };
        faults.push(report(gate, &["test export::quotes_a_comma ... FAILED"]));
    }
    for problem in overview.pull_request_problems() {
        faults.push(match problem {
            Problem::Closed => report(Fault::Closed, &said),
            Problem::Conflict(base) => {
                let base = base.to_owned();
                report(Fault::Conflict { base }, &["src/mailer.rs"])
            }
            Problem::ChangesRequested(by) => {
                let by = by.into_iter().map(str::to_owned).collect();
                report(Fault::ChangesRequested { by }, &said)
            }
            Problem::ChecksFailed(names) => {
                let name = names.join(", ");
                let line = "test login_locks_after_5_attempts ... FAILED";
                report(Fault::CheckFailed { name }, &[line])
            }
            Problem::Merged => continue,
        });
    }
    let task = overview.task.id;
    FixPlan {
        pull_request: overview.pull_request.as_ref().map(|open| open.number),
        prompt: format!("Fix what is wrong with task {task}.\n\n## What the user asked for\n"),
        ignored_comments: 0,
        faults,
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

/// A task whose last gate `name` waits for that of task 19 of the project `of`, or of
/// its own project.
pub(crate) fn waiting(id: u64, name: &str, of: Option<&str>, seconds: u64) -> TaskOverview {
    let mut overview = TaskOverview {
        running_check: None,
        ..verifying(id, (4, 4, name), seconds)
    };
    overview.task.waiting_check = Some(Box::new(CheckWaiting {
        name: name.to_owned(),
        number: 4,
        total: 4,
        waits_for: OtherTask {
            project: of.map(|name| name.parse().unwrap()),
            task: TaskId::new(19).unwrap(),
        },
    }));
    overview
}

/// A project that is registered as `name`, in `/code/<name>`.
pub(crate) fn project(name: &str) -> Project {
    let name: ProjectName = name.parse().unwrap();
    Project {
        display_name: DisplayName::from(&name),
        git_dir: format!("/code/{name}/.git").into(),
        name,
    }
}

/// The spaces of projects with these `names`, the first one shown.
pub(crate) fn spaces(names: &[&str]) -> Spaces {
    let mut spaces = Spaces::new();
    for name in names {
        spaces.insert(&project(name), (*name).to_owned());
    }
    spaces
}

/// An app that has one project, `app`, and no task and no message yet.
pub(crate) fn blank_app(scheme: Scheme) -> App {
    App::new(spaces(&["app"]), Theme::new(scheme, Depth::Exact))
}

/// Tells the app what the daemon says about the shown project.
pub(crate) fn from_daemon(app: &mut App, update: Update) {
    let number = app.spaces.shown().number;
    app.daemon(number, update);
}

/// An app that has the `tasks`, as after a snapshot.
pub(crate) fn app(scheme: Scheme, tasks: Vec<TaskOverview>) -> App {
    let mut app = blank_app(scheme);
    from_daemon(
        &mut app,
        Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
    );
    from_daemon(
        &mut app,
        Update::Message(Response::Slots(Slots {
            max_parallel: std::num::NonZeroUsize::new(4),
            used: 0,
        })),
    );
    app
}

/// An app that follows several projects, `(name, label, tasks)` for each, in this
/// order, with the first one shown. Each has its tasks as after a snapshot.
pub(crate) fn projects_app(scheme: Scheme, projects: &[(&str, &str, Vec<TaskOverview>)]) -> App {
    let mut spaces = Spaces::new();
    for (name, label, _) in projects {
        spaces.insert(&project(name), (*label).to_owned());
    }
    let mut app = App::new(spaces, Theme::new(scheme, Depth::Exact));
    for (number, (_, _, tasks)) in (1..).zip(projects) {
        let tasks = tasks.clone();
        app.daemon(
            number,
            Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
        );
        let slots = Slots {
            max_parallel: std::num::NonZeroUsize::new(4),
            used: 0,
        };
        app.daemon(number, Update::Message(Response::Slots(slots)));
    }
    app
}

/// An app without a project.
pub(crate) fn no_project(scheme: Scheme) -> App {
    let spaces = Spaces::new();
    App::new(spaces, Theme::new(scheme, Depth::Exact))
}

/// The projects of the pictures in `docs/terminal-ui-design.md`. `app` is shown.
/// A task of `api` began to need the user while the board of `app` was open, so
/// `api` has a mark.
pub(crate) fn four_projects(scheme: Scheme) -> App {
    let api = vec![
        task(1, TaskState::NeedsReview, "the task changed nothing", 600),
        task(2, TaskState::Failed, "test: exit code 101", 300),
        task(3, TaskState::Running, "started", 20),
        task(4, TaskState::Passed, "all checks passed", 3600),
    ];
    let website = vec![task(1, TaskState::Passed, "all checks passed", 7200)];
    let (tasks, _) = like_the_design();
    let mut app = projects_app(
        scheme,
        &[
            ("app", "app", tasks),
            ("api", "api", api),
            ("website", "website", website),
            ("docs", "docs", Vec::new()),
        ],
    );
    if let Some(space) = app.spaces.by_number_mut(2) {
        space.is_marked = true;
    }
    app
}

/// The home directory of the person in the tests of the dialogs about a project.
pub(crate) const HOME: &str = "/home/dev";

/// The Git repositories that the dialog that adds a project finds, in the order
/// of the design.
pub(crate) fn repositories() -> Vec<PathBuf> {
    let folders = [
        "shop/api",
        "blog/api",
        "src/billing",
        "src/Design System",
        "work/reports",
        "work/price-importer",
    ];
    folders
        .map(|folder| PathBuf::from(HOME).join(folder))
        .to_vec()
}

/// The projects of the design, as a person who manages them has them: the home
/// directory is known, so that paths are shown with `~`.
pub(crate) fn managing(scheme: Scheme) -> App {
    let mut app = four_projects(scheme);
    app.home = Some(PathBuf::from(HOME));
    app
}

/// `count` projects with a task or two each, of which the `shown`th is shown. The
/// third has a label in Japanese and the fifth one that is too long.
pub(crate) fn many_projects(scheme: Scheme, count: usize, shown: usize) -> App {
    let names: Vec<String> = (1..=count)
        .map(|number| format!("project-{number}"))
        .collect();
    let all: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(at, name)| {
            let label = match at {
                2 => "検索結果の並べ替え",
                4 => "a project with a very long name",
                _ => name,
            };
            let number = u64::try_from(at).unwrap_or(0) + 1;
            let state = if at % 3 == 0 {
                TaskState::NeedsReview
            } else {
                TaskState::Running
            };
            let tasks = vec![
                task(1, state, "why", 60),
                task(2, TaskState::Passed, "all checks passed", 600 * number),
            ];
            (name.as_str(), label, tasks)
        })
        .collect();
    let mut app = projects_app(scheme, &all);
    app.show(&names[shown].parse().unwrap());
    app
}

/// Every state, from the transition table.
pub(crate) fn states() -> Vec<TaskState> {
    let mut all = Vec::new();
    for (from, _, to) in transitions() {
        for state in from.into_iter().chain([to]) {
            if !all.contains(&state) {
                all.push(state);
            }
        }
    }
    all
}

/// Tells the app that a task is now like `overview`.
pub(crate) fn put(app: &mut App, overview: TaskOverview) {
    let mut tasks: Vec<TaskOverview> = app.spaces.shown().live.tasks().cloned().collect();
    tasks.retain(|other| other.task.id != overview.task.id);
    tasks.push(overview);
    tasks.sort_by_key(|overview| overview.task.id);
    from_daemon(
        app,
        Update::Message(Response::Snapshot(Snapshot { seq: 2, tasks })),
    );
}

/// Draws the app on a screen of `width` and `height`.
pub(crate) fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    render_at(app, now(), (width, height))
        .backend()
        .buffer()
        .clone()
}

/// Draws the app as it is at the time `now`. The backend also has the cursor.
pub(crate) fn render_at(
    app: &mut App,
    now: SystemTime,
    (width, height): (u16, u16),
) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(app, now, frame)).unwrap();
    app.settle_talk();
    app.settle_selection();
    terminal
}

/// Opens the conversation of task `id`, whose agent runs, and has the agent print
/// `output` on its screen. Forgets what was sent to the session.
pub(crate) fn talk_to(app: &mut App, id: u64, size: (u16, u16), output: &[u8]) {
    app.spaces.shown_mut().select(TaskId::new(id).unwrap());
    app.talk_to_current();
    render(app, size.0, size.1);
    let given = app.to_session.drain(..).find_map(|command| match command {
        Command::Open { size, .. } => Some(size),
        _ => None,
    });
    let size: TerminalSize = given.expect("the session was opened");
    tell(app, What::Message(Response::SessionResized(size)));
    let bytes = output.to_vec();
    tell(
        app,
        What::Message(Response::SessionOutput(SessionOutput { bytes })),
    );
}

/// Tells the app what comes from the session of the open conversation.
pub(crate) fn tell(app: &mut App, what: What) {
    let number = app.talk.as_ref().expect("a conversation is open").number;
    app.session(crate::session::Update { number, what });
}

/// The board of [`like_the_design`] with task 18 in a conversation.
pub(crate) fn talking_like_the_design(scheme: Scheme, size: (u16, u16)) -> App {
    let (mut tasks, mut results) = like_the_design();
    let chosen = tasks.iter_mut().find(|task| task.task.id.get() == 18);
    let chosen = chosen.unwrap();
    chosen.interactive = true;
    chosen.task.state = TaskState::Running;
    chosen.state_since = now() - Duration::from_secs(4);
    results.details.task = chosen.task.clone();
    (results.details.runs, results.details.interactive) = (2, true);
    let mut app = app(scheme, tasks);
    render(&mut app, size.0, size.1);
    // Like an agent that draws from the first row on.
    let output = "\x1b[35m>\x1b[m \x1b[2mKeep the limit at 5 attempts, as the spec says.\x1b[m\r\n\r\n\
                  \x1b[35m●\x1b[m Done. The limit is 5, as the spec says. I restored\r\n  \
                  docs/spec/auth.md and both tests, and they pass.\r\n    \
                  Edit src/rate_limit.rs (\x1b[32m+1\x1b[m \x1b[31m-1\x1b[m)\r\n    \
                  Restore docs/spec/auth.md, tests/legacy_login.rs\r\n  \
                  The new dependency in Cargo.lock is still there. Is that fine?\r\n\r\n\
                  \x1b[90m────────────────────────────────────────────────────────────\x1b[m\r\n\
                  \x1b[1;35m>\x1b[m ";
    talk_to(&mut app, 18, size, output.as_bytes());
    give_results(&mut app, results);
    let number = app.talk.as_ref().unwrap().number;
    app.changes_answered(number, Ok((1, Some(changes_like_the_design()))));
    app
}

/// What the agent of [`talking_like_the_design`] has changed.
fn changes_like_the_design() -> ChangesSoFar {
    let limit = "@@ -12,7 +12,7 @@ impl RateLimit {\n     /// How often one address can try to log in.\n     \
                 pub fn attempts(&self) -> u32 {\n-        10\n+        5\n     }\n \n     \
                 /// How long it waits after the last one.\n";
    let spec = "@@ -41,3 +41,5 @@\n ## Failed logins\n \n+After 5 failed attempts within a minute, the \
                address is refused\n+for 15 minutes.\n The answer does not say whether the account exists.\n";
    let test = "@@ -0,0 +1,9 @@\n+//! Clients from before version 2 log in without a token.\n+\n\
                +use app::login;\n+\n+#[test]\n+fn an_old_client_can_log_in() {\n\
                +    let answer = login(\"dev\", None);\n+    assert!(answer.is_ok());\n+}\n";
    ChangesSoFar {
        files: vec![
            so_far("docs/spec/auth.md", Change::Modified, (2, 0), spec),
            so_far("src/rate_limit.rs", Change::Modified, (1, 1), limit),
            so_far("tests/legacy_login.rs", Change::Added, (9, 0), test),
        ],
        total: 3,
    }
}

/// This many lines that begin with `name` and have a number each.
pub(crate) fn numbered(name: &str, lines: u64) -> String {
    let lines: Vec<String> = (1..=lines).map(|line| format!("{name} {line}\n")).collect();
    lines.concat()
}

/// A file with the patch `lines`, which adds and deletes this many lines.
pub(crate) fn so_far(
    path: &str,
    change: Change,
    (added, deleted): (u64, u64),
    lines: &str,
) -> FileSoFar {
    FileSoFar {
        path: path.to_owned(),
        change,
        content: Content::Lines {
            added,
            deleted,
            patch: lines.as_bytes().to_vec(),
        },
    }
}

/// Whether `char` can change what the terminal shows or the direction of the text.
pub(crate) fn controls(char: char) -> bool {
    char.is_control()
        || matches!(
            char,
            '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

/// Checks that `rows`, the rows of one line in `columns` with the spaces that hang after
/// them, are broken between words: each fits but for those spaces, no row but the first
/// begins with a space, and a word that goes on in the next row is wider than a row. A
/// row may end at Chinese, Japanese, and emoji, which are written without spaces.
pub(crate) fn assert_between_words(rows: &[String], columns: usize) {
    // Kana, Chinese characters, full and half width forms, and emoji.
    let is_without_spaces = |char: char| {
        matches!(
            char,
            '\u{3000}'..='\u{30ff}'
                | '\u{4e00}'..='\u{9fff}'
                | '\u{ff00}'..='\u{ff9f}'
                | '\u{1f000}'..='\u{1faff}'
        )
    };
    let is_in_word =
        |grapheme: &&str| !grapheme.trim().is_empty() && !grapheme.starts_with(is_without_spaces);
    for row in rows {
        let hangs = &row[fit_row(row, columns).len()..];
        assert!(hangs.trim().is_empty(), "{row:?} is wider than {columns}");
    }
    for pair in rows.windows(2) {
        let (before, after) = (&pair[0], &pair[1]);
        assert!(!after.starts_with(' '), "{after:?} begins with a space");
        let head = before.graphemes(true).rev().take_while(is_in_word);
        let tail = after.graphemes(true).take_while(is_in_word);
        let (head, tail): (Vec<&str>, Vec<&str>) = (head.collect(), tail.collect());
        if head.is_empty() || tail.is_empty() {
            continue;
        }
        let word: usize = head.iter().chain(&tail).map(|it| width(it)).sum();
        assert!(
            word > columns,
            "a word of {word} columns is broken in {columns}: {before:?} {after:?}"
        );
    }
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
    let run = AgentReport {
        run: 1,
        agent: Some("claude".to_owned()),
        prompt: overview.prompt.clone(),
        agent_prompt: overview.prompt.clone(),
        fix: Vec::new(),
        last_message: None,
        note: None,
        issue: None,
    };
    let details = TaskDetails {
        task: overview.task.clone(),
        worktree: PathBuf::from("/worktree"),
        agent: Some("claude".to_owned()),
        interactive: false,
        prompt: overview.prompt.clone(),
        scope: Vec::new(),
        agent_prompt: overview.prompt.clone(),
        agent_runs: vec![run],
        commit: None,
        runs: 1,
        back_in_run: None,
        checks: Vec::new(),
        unfinished_checks: Vec::new(),
        limits: Vec::new(),
        risk: None,
        signals: Vec::new(),
        decision: None,
        diff: None,
        pull_request: overview.pull_request.clone(),
        pull_request_status: overview.pull_request_status.clone(),
        pull_request_unreachable: overview.pull_request_unreachable.clone(),
        push_failed: overview.push_failed.clone(),
        issue: overview.issue.clone(),
        logs: vec![log("setup", "setup", true), log("agent", "agent", true)],
    };
    Results {
        details,
        commits: Ok(Vec::new()),
        running_gate: None,
    }
}

/// A run whose agent got `whole` for `prompt`.
pub(crate) fn agent_run(run: u32, agent: &str, prompt: &str, whole: &str) -> AgentReport {
    AgentReport {
        run,
        agent: Some(agent.to_owned()),
        prompt: Some(prompt.to_owned()),
        agent_prompt: Some(whole.to_owned()),
        fix: Vec::new(),
        last_message: None,
        note: None,
        issue: None,
    }
}

/// A run that fixes two things, whose agent got `whole` for `prompt`.
pub(crate) fn fix_run(run: u32, agent: &str, prompt: &str, whole: &str) -> AgentReport {
    let name = "test".to_owned();
    let base = "main".to_owned();
    AgentReport {
        fix: vec![Fault::CheckFailed { name }, Fault::Conflict { base }],
        ..agent_run(run, agent, prompt, whole)
    }
}

/// `results` of a task whose agent had these `runs`.
pub(crate) fn asked_in(mut results: Results, runs: Vec<AgentReport>) -> Results {
    let details = &mut results.details;
    if let Some(last) = runs.last().cloned() {
        details.runs = last.run;
        (details.agent, details.prompt) = (last.agent, last.prompt);
        details.agent_prompt = last.agent_prompt;
    }
    details.agent_runs = runs;
    results
}

/// What was asked in a task, after `o`, by the name of the picture: in one that ran once,
/// in one that ran again with another prompt, in one whose second run was a fix, and in
/// one whose agents got a long text before the prompt.
pub(crate) fn asked_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    const ASKED: &str = "Use the new logger in the mailer\n\n\
                         The old one writes to a file that nobody reads.";
    const AGAIN: &str = "Log the address of the receiver too\n\n\
                         Support needs it to find a lost mail.";
    const FIX: &str = "Fix what is wrong with task 11. An agent worked on it before you, \
                       in this worktree and on the branch nook/11.\n\n\
                       ## The pull request conflicts with main\n\n\
                       Merge origin/main.";
    const RULES: &str = "You work in the repository of a shop.\n\
                         Read CONTRIBUTING.md before you change anything.\n\
                         Write a test for everything that you change.";
    // The agent of the retry also gets what was asked first.
    let asked = |prompt: &str| {
        let mut requests = Requests::new(Some(ASKED.to_owned()));
        requests.add(Some(prompt));
        requests.text(prompt)
    };
    let ruled = |run, prompt| {
        let whole = format!("{RULES}\n\n{}\n\n{FORM}", asked(prompt));
        agent_run(run, "claude-rules", prompt, &whole)
    };
    let skilled = |text: &str| format!("/pstack:poteto-mode {text}\n\n{FORM}");
    let poteto = |run, prompt| agent_run(run, "claude-poteto", prompt, &skilled(&asked(prompt)));
    let shown = |runs| {
        let (tasks, _) = like_the_design();
        let mut app = app(scheme, tasks);
        app.spaces.shown_mut().select(TaskId::new(11).unwrap());
        app.settle_details();
        render(&mut app, size.0, size.1);
        let overview = app.spaces.shown().selected_task().unwrap().clone();
        let files = [("src/mailer.rs", Some((12, 5)))];
        let results = changed(results(&overview), &["Use the new logger"], &files);
        let results = checked(results, "test", 0, OnFail::Fail);
        open(&mut app, asked_in(results, runs), &text_like_the_design);
        press_keys(&mut app, "o");
        app
    };
    let first = agent_run(1, "claude", ASKED, &format!("{ASKED}\n\n{FORM}"));
    let fix = fix_run(2, "claude-poteto", FIX, &skilled(FIX));
    vec![
        ("asked", shown(vec![poteto(1, ASKED)])),
        ("asked-runs", shown(vec![first, poteto(2, AGAIN)])),
        ("asked-fix", shown(vec![poteto(1, ASKED), fix])),
        ("asked-long", shown(vec![ruled(1, ASKED), ruled(2, AGAIN)])),
    ]
}

/// The dialog for the pull request of a task that was retried with another prompt.
pub(crate) fn pull_request_of_a_retry(scheme: Scheme, size: (u16, u16)) -> App {
    let (tasks, _) = like_the_design();
    let mut app = app(scheme, tasks);
    app.spaces.shown_mut().select(TaskId::new(11).unwrap());
    app.settle_details();
    render(&mut app, size.0, size.1);
    app.event(Event::Key(KeyCode::Char('p').into()));
    let Some(Ask::Plan { form, task, .. }) = app.asks.pop() else {
        panic!("the daemon was not asked");
    };
    let mut plan = plan(task.get(), None);
    plan.body = "Checked by Nook:\n\n\
                 - gates: ✓ format ✓ lint ✓ test ✓ mutation\n\
                 - approved: nothing needed a person\n\
                 - runs: 2\n\n\
                 <details>\n<summary>Prompt of run 2</summary>\n\n\
                 > Log the address of the receiver too\n\n\
                 </details>\n\n\
                 <details>\n<summary>Prompt of run 1</summary>\n\n\
                 > Use the new logger in the mailer\n\n\
                 </details>\n"
        .to_owned();
    app.answered(Answer::Plan {
        form,
        plan: Ok(plan),
    });
    app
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
            timeout: None,
            taken_from: None,
        },
    });
    results
}

/// Adds a check that was stopped at its limit of `limit`, and its log.
pub(crate) fn timed_out(results: Results, name: &str, limit: Duration) -> Results {
    let mut results = checked(results, name, 0, OnFail::Fail);
    if let Some(check) = results.details.checks.last_mut() {
        check.result.outcome = CheckOutcome::TimedOut;
        check.result.exit_code = None;
        check.result.duration = limit;
        check.result.timeout = Some(limit);
    }
    results
}

/// Task 21, which failed because its gate `mutants` did not finish within 45 minutes,
/// after `lint` passed.
pub(crate) fn did_not_finish() -> (TaskOverview, Results) {
    let overview = TaskOverview {
        previous_state: Some(TaskState::Verifying),
        ..task(
            21,
            TaskState::Failed,
            "checks failed: \"mutants\" did not finish in 45m",
            50 * 60,
        )
    };
    let results = changed(
        results(&overview),
        &["Sort the results"],
        &[("src/search.rs", Some((12, 4)))],
    );
    let results = checked(results, "lint", 0, OnFail::Fail);
    let results = timed_out(results, "mutants", Duration::from_mins(45));
    (overview, results)
}

/// Adds gates without a result to the last run, after those that have one.
pub(crate) fn unfinished(mut results: Results, gates: &[(&str, UnfinishedState)]) -> Results {
    let run = results.details.runs;
    let ended = { results.details.checks.iter() }.filter(|check| check.run == run);
    let prefix = if run == 1 {
        String::new()
    } else {
        format!("run-{run}/")
    };
    let checks = gates.iter().zip(ended.count() + 1..);
    results.details.unfinished_checks = checks
        .map(|(&(name, state), number)| UnfinishedCheck {
            step: format!("{prefix}check-{number}"),
            run,
            name: name.to_owned(),
            state,
        })
        .collect();
    results
}

/// `results` as they are for a run from before Nook recorded the names of its gates.
pub(crate) fn without_names(mut results: Results) -> Results {
    results.details.unfinished_checks.clear();
    results
}

/// Task 17 whose second gate failed, so that the two gates after it did not run.
pub(crate) fn second_gate_failed() -> (TaskOverview, Results) {
    let overview = TaskOverview {
        prompt: Some("Export the customer list as CSV".to_owned()),
        previous_state: Some(TaskState::Verifying),
        ..task(17, TaskState::Failed, "lint: exit code 1", 140)
    };
    let files = [("src/export.rs", Some((48, 3)))];
    let results = changed(results(&overview), &["Export the customer list"], &files);
    let results = checked(results, "format", 0, OnFail::Fail);
    let results = checked(results, "lint", 1, OnFail::Fail);
    let not_run = ["mutants", "coverage"].map(|name| (name, UnfinishedState::DidNotRun));
    (overview, unfinished(results, &not_run))
}

/// Task 19 while its third gate runs, for 1 minute and 20 seconds, and the fourth is
/// still to come.
pub(crate) fn third_gate_runs() -> (TaskOverview, Results) {
    let overview = TaskOverview {
        prompt: Some("Replace the hand-written date parser".to_owned()),
        ..verifying(19, (3, 4, "test"), 140)
    };
    let files = [("src/date.rs", Some((31, 112)))];
    let results = changed(results(&overview), &["Use a library for dates"], &files);
    let results = checked(results, "format", 0, OnFail::Fail);
    let mut results = checked(results, "lint", 0, OnFail::Fail);
    results.details.logs.push(log("check-3", "test", false));
    results.running_gate = Some(RunningGate {
        step: "check-3".to_owned(),
        name: "test".to_owned(),
        since: now() - Duration::from_secs(80),
    });
    let gates = [
        ("test", UnfinishedState::Running),
        ("mutants", UnfinishedState::ToCome),
    ];
    (overview, unfinished(results, &gates))
}

/// Task 21 while its last gate waits for that of task 19 of the project `of`, or of its
/// own project.
pub(crate) fn last_gate_waits(of: Option<&str>) -> (TaskOverview, Results) {
    let overview = TaskOverview {
        prompt: Some("Sort the results by date".to_owned()),
        ..waiting(21, "mutants", of, 140)
    };
    let files = [("src/search.rs", Some((12, 4)))];
    let mut results = changed(results(&overview), &["Sort the results"], &files);
    for name in ["format", "lint", "test"] {
        results = checked(results, name, 0, OnFail::Fail);
    }
    let gates = [("mutants", UnfinishedState::Waiting)];
    (overview, unfinished(results, &gates))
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
    let wanted = app.wanted();
    app.read(Read::Results {
        project: app.spaces.shown().project.clone(),
        task: results.details.task.id,
        revision: wanted.map_or(0, |wanted| wanted.revision),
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

/// Tasks like those in the pictures of `docs/terminal-ui-design.md`, so that the
/// two can be compared, and the results of task 18 among them.
pub(crate) fn like_the_design() -> (Vec<TaskOverview>, Results) {
    let tasks = tasks_like_the_design();
    let chosen = tasks.iter().find(|task| task.task.id.get() == 18);
    let results = results_like_the_design(chosen.unwrap());
    (tasks, results)
}

fn closed_like_the_design() -> Vec<TaskOverview> {
    let closed = [
        (
            7,
            TaskState::Cleaned,
            "Add a health check for the worker",
            "removed the worktree and deleted the merged branch",
            3,
        ),
        (
            8,
            TaskState::Dropped,
            "Cache the rendered Markdown",
            "measured it, not worth the extra state",
            2,
        ),
        (
            9,
            TaskState::Dropped,
            "Try another HTML sanitizer",
            "superseded by task 18",
            1,
        ),
    ];
    closed
        .into_iter()
        .map(|(id, state, prompt, reason, days)| TaskOverview {
            prompt: Some(prompt.to_owned()),
            previous_state: Some(TaskState::Passed),
            ..task(id, state, reason, days * 86400)
        })
        .collect()
}

fn tasks_like_the_design() -> Vec<TaskOverview> {
    use TaskState::{Error, Failed, NeedsReview, Passed, Preparing, Queued, Running};
    let (spec, risk, lint) = (
        "every check passed, but Specs are approved by humans",
        "every check passed, but high risk: deletes data",
        "every check passed, but lint: passed before, exit code 1 now",
    );
    let login = "Add rate limiting to the login endpoint\n\n\
                 An attacker can try passwords as fast as the server answers.";
    let api = "Regenerate the API client from the schema";
    let config = "Fix the crash when the config file is empty";
    // With the minutes since the state began.
    let rows = [
        (
            10,
            Passed,
            "Remove the unused feature flags",
            "every check passed",
            1440,
        ),
        (
            11,
            Passed,
            "Use the new logger in the mailer",
            "every check passed",
            300,
        ),
        (
            12,
            NeedsReview,
            "Delete accounts never confirmed",
            risk,
            120,
        ),
        (14, NeedsReview, config, "the task changed nothing", 60),
        (
            15,
            Error,
            "Move image uploads to a background job",
            "agent: exit code 1",
            60,
        ),
        (16, NeedsReview, api, lint, 50),
        (
            17,
            Failed,
            "Export the customer list as CSV",
            "test: exit code 101",
            25,
        ),
        (18, NeedsReview, login, spec, 12),
        (
            20,
            Running,
            "Sort the search results by newest first",
            "setup finished",
            8,
        ),
        (
            21,
            Running,
            "Rework the settings page",
            "setup finished",
            21,
        ),
        (
            22,
            Preparing,
            "Show unread messages in the sidebar",
            "a slot became free",
            0,
        ),
        (
            23,
            Queued,
            "Update the changelog for 0.4.0",
            "waits for a slot",
            1,
        ),
    ];
    let mut tasks: Vec<TaskOverview> = rows
        .into_iter()
        .map(|(id, state, prompt, reason, minutes)| TaskOverview {
            prompt: Some(prompt.to_owned()),
            issue: [(12, 47), (14, 55), (17, 49), (18, 52)]
                .iter()
                .find_map(|&(task, number)| (task == id).then(|| issue(number))),
            previous_state: match state {
                Error => Some(Running),
                NeedsReview | Failed | Passed => Some(TaskState::Verifying),
                _ => None,
            },
            ..task(id, state, reason, minutes * 60)
        })
        .collect();
    tasks.extend(closed_like_the_design());
    tasks.push(TaskOverview {
        prompt: Some("Replace the hand-written date parser".to_owned()),
        ..verifying(19, (2, 4, "lint"), 60)
    });
    tasks.sort_by_key(|overview| overview.task.id);
    tasks
}

fn results_like_the_design(chosen: &TaskOverview) -> Results {
    let results = changed(
        results(chosen),
        &[
            "Limit the login attempts per email address",
            "Update the spec to 10 attempts a minute",
            "Remove the old login form",
        ],
        &[
            ("docs/spec/auth.md", Some((2, 2))),
            ("src/auth/limit.rs", Some((84, 0))),
            ("src/auth/login.rs", Some((12, 5))),
            ("Cargo.lock", Some((9, 0))),
            ("tests/login.rs", Some((31, 8))),
            ("tests/legacy_login.rs", Some((0, 46))),
        ],
    );
    let results = checked(results, "format", 0, OnFail::Fail);
    let results = checked(results, "lint", 0, OnFail::Fail);
    let results = checked(results, "test", 0, OnFail::Fail);
    let mut results = checked(results, "mutation", 2, OnFail::Review);
    let check = |name: &str| {
        Some(Subject::Check {
            name: name.to_owned(),
        })
    };
    let spec = Subject::File {
        path: "docs/spec/auth.md".to_owned(),
        line: Some(20),
    };
    results.details.signals = vec![
        signal(
            SignalKind::ProtectedFileChanged,
            Some(spec),
            "Specs are approved by humans",
        ),
        signal(
            SignalKind::ProtectedFileChanged,
            Some(file("tests/legacy_login.rs")),
            "Tests are not deleted",
        ),
        signal(
            SignalKind::HighRisk,
            Some(file("Cargo.lock")),
            "A dependency changed",
        ),
        signal(
            SignalKind::GateNotPassed,
            check("mutation"),
            "mutation: exit code 2",
        ),
        signal(
            SignalKind::ResultChanged,
            check("test"),
            "test: exit code 101 before, passed now",
        ),
    ];
    results
}

/// What GitHub says when mika asks for changes, with the comments of the picture
/// `pull-request-details` of the design. The checks passed.
pub(crate) fn mika_asks_for_changes() -> PullRequestStatus {
    use PullRequestCheckOutcome::Passed;
    let status = with_check(with_check(github(), "build", Passed), "test", Passed);
    let status = with_review(status, "mika", ReviewVerdict::ChangesRequested, false);
    let status = with_comment(status, "mika", None, "Two things before this can go in.");
    let export = Some(("src/export.ts", 73));
    let text = "trim() also removes spaces that belong to the name.";
    let status = with_comment(status, "mika", export, text);
    let help = Some(("src/main.ts", 15));
    with_comment(status, "mika", help, "Please add a line to the help text.")
}

/// What GitHub says when a check failed and its log was fetched, and another runs.
pub(crate) fn test_fails_on_github() -> PullRequestStatus {
    use PullRequestCheckOutcome::{Failed, Passed, Running};
    let status = with_check(with_check(github(), "build", Passed), "test", Failed);
    with_log(with_check(status, "lint", Running), "test")
}

/// What GitHub says when `main` changed the files of the task, and the checks passed.
pub(crate) fn main_moved_on() -> PullRequestStatus {
    use PullRequestCheckOutcome::Passed;
    let status = with_check(with_check(github(), "build", Passed), "test", Passed);
    conflicting(status, Some(&["src/export.ts", "src/main.ts"]))
}

/// What GitHub says when a check failed and `main` changed a file of the task.
pub(crate) fn failed_and_in_conflict() -> PullRequestStatus {
    conflicting(test_fails_on_github(), Some(&["src/export.ts"]))
}

/// Gives `overview`, which passed, the pull request 40 of the pictures with `status`.
fn with_github(overview: &mut TaskOverview, status: PullRequestStatus) {
    let title = title_of(overview);
    overview.task.state = TaskState::Passed;
    overview.task.reason = "every check passed".to_owned();
    overview.pull_request = Some(PullRequest {
        title,
        ..pull_request(overview.task.id.get())
    });
    overview.pull_request_status = Some(status);
}

fn title_of(overview: &TaskOverview) -> String {
    let prompt = overview.prompt.as_deref().unwrap_or_default();
    prompt.lines().next().unwrap_or_default().to_owned()
}

/// The tasks of [`like_the_design`], and the results of task 12, which passed, and
/// whose pull request has the `status` of GitHub, as in the picture
/// `pull-request-details`.
pub(crate) fn like_the_design_with_a_review(
    status: PullRequestStatus,
) -> (Vec<TaskOverview>, Results) {
    let (mut tasks, _) = like_the_design();
    let chosen = by_id(&mut tasks, 12);
    with_github(chosen, status);
    let files = [
        ("src/export.ts", Some((4, 1))),
        ("src/main.ts", Some((1, 0))),
    ];
    let results = changed(
        results(chosen),
        &["Delete accounts never confirmed"],
        &files,
    );
    let results = checked(results, "test", 0, OnFail::Fail);
    let results = checked(results, "mutation", 0, OnFail::Review);
    (tasks, results)
}

/// The details of task 12 of [`like_the_design_with_a_review`], open over its board.
pub(crate) fn review_details(scheme: Scheme, size: (u16, u16), status: PullRequestStatus) -> App {
    let (tasks, results) = like_the_design_with_a_review(status);
    let mut app = app(scheme, tasks);
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    render(&mut app, size.0, size.1);
    open(&mut app, results, &text_like_the_design);
    app
}

fn by_id(tasks: &mut [TaskOverview], id: u64) -> &mut TaskOverview {
    let found = tasks.iter_mut().find(|task| task.task.id.get() == id);
    found.unwrap()
}

/// The tasks of [`like_the_design`], where some have a pull request that needs the
/// user and one that does not, and another was merged.
/// Tasks whose pull requests need nothing of the user, one for each way that GitHub can
/// be about them, and one that works again and has the pull request of an earlier run.
pub(crate) fn ready_pull_requests() -> Vec<TaskOverview> {
    use PullRequestCheckOutcome::{Passed, Running};
    let ready = |id, prompt: &str, number, status| TaskOverview {
        prompt: Some(prompt.to_owned()),
        pull_request: Some(PullRequest {
            number,
            ..pull_request(id)
        }),
        ..with_status(id, status, 20 * 60)
    };
    let passed = || with_check(github(), "test", Passed);
    let pushed = PullRequestStatus {
        checks_registered: false,
        mergeability: Mergeability::Unknown,
        rules: Rules::Unknown,
        ..github()
    };
    let draft = PullRequestStatus {
        is_draft: true,
        ..passed()
    };
    let approval = PullRequestStatus {
        rules: Rules::NeedsApproval,
        ..passed()
    };
    let again = TaskOverview {
        prompt: Some("Rework the settings page".to_owned()),
        commit: None,
        pull_request: Some(PullRequest {
            number: 209,
            ..pull_request(36)
        }),
        pull_request_status: Some(passed()),
        runs: 2,
        ..task(36, TaskState::Running, "", 3 * 60)
    };
    vec![
        ready(30, "Show the plan on the invoice", 211, passed()),
        ready(31, "Add a dark mode", 212, github()),
        ready(
            32,
            "Sort the search results",
            213,
            with_check(passed(), "lint", Running),
        ),
        ready(33, "Update the changelog", 214, pushed),
        ready(34, "Remove the unused flags", 215, draft),
        ready(35, "Add rate limiting", 216, approval),
        ready(37, "Export the audit log", 217, other_commits()),
        again,
    ]
}

pub(crate) fn like_the_design_with_pull_requests() -> Vec<TaskOverview> {
    use PullRequestCheckOutcome::{Passed, Running};
    let (mut tasks, _) = like_the_design();
    let new = |id, prompt: &str, state| TaskOverview {
        prompt: Some(prompt.to_owned()),
        previous_state: Some(TaskState::Verifying),
        ..task(id, state, "every check passed", 40 * 60)
    };
    let mut failed = new(24, "Show the plan on the invoice", TaskState::Passed);
    with_github(&mut failed, test_fails_on_github());
    let merged = TaskOverview {
        previous_state: Some(TaskState::Passed),
        pull_request: Some(PullRequest {
            number: 38,
            ..pull_request(25)
        }),
        ..task(25, TaskState::Merged, "PR #38", 2 * 86400)
    };
    let runs = with_check(with_check(github(), "build", Passed), "lint", Running);
    with_github(by_id(&mut tasks, 10), runs);
    with_github(by_id(&mut tasks, 11), main_moved_on());
    with_github(by_id(&mut tasks, 12), mika_asks_for_changes());
    tasks.extend([
        failed,
        TaskOverview {
            prompt: Some("Add a dark mode".to_owned()),
            ..merged
        },
    ]);
    tasks.sort_by_key(|overview| overview.task.id);
    tasks
}

/// The texts of the results of [`like_the_design`].
pub(crate) fn text_like_the_design(source: &Source) -> [String; 2] {
    let text = match source {
        Source::File { .. } => {
            "file docs/spec/auth.md\n\
             @@ -18,9 +18,9 @@ ## Login\n \
             A login needs an email address and a password.\n \n\
             -After 5 failed attempts the account is locked for 15 minutes, and an email is sent.\n\
             +After 10 failed attempts in a minute, further attempts are refused for a minute.\n \n \
             The answer never says whether the email address exists.\n \n\
             -Example: the sixth attempt with a correct password is refused.\n\
             +Example: the eleventh attempt within a minute is refused.\n"
        }
        Source::Log { .. } => {
            "running 3 tests\n\
             test login_is_limited ... ok\n\
             test export_has_a_header ... FAILED\n\
             test login_works ... ok\n\n\
             error: test failed, to rerun pass `--lib`\n"
        }
        Source::Commit { .. } => return named(source),
    };
    [text.to_owned(), String::new()]
}

/// Presses a key for each of `keys`, where `\u{14}` is `ctrl+t`, as terminals send it,
/// and `\u{19}` is down, and gives a dialog that asks for them the agents
/// of a `nook.toml`, or what a pull request would be.
pub(crate) fn press_keys(app: &mut App, keys: &str) {
    for key in keys.chars() {
        let key = match key {
            '\t' => KeyCode::Tab.into(),
            '\u{14}' => control('t'),
            '\n' => KeyCode::Enter.into(),
            '\u{19}' => KeyCode::Down.into(),
            key => KeyCode::Char(key).into(),
        };
        app.event(Event::Key(key));
    }
    match app.asks.pop() {
        Some(Ask::Repositories { form, .. }) => {
            let found = Ok(repositories());
            app.answered(Answer::Repositories { form, found });
        }
        Some(Ask::Agents { form, .. }) => {
            let agents = ["claude", "codex", "tests"].map(str::to_owned);
            let agents = Ok(agents.to_vec());
            app.answered(Answer::Agents { form, agents });
        }
        Some(Ask::Issues { form, .. }) => {
            let issues = Ok(issues());
            app.answered(Answer::Issues { form, issues });
        }
        Some(Ask::FixPlan { form, .. }) => {
            let plan = Ok(Box::new(fix_plan(app)));
            app.answered(Answer::FixPlan { form, plan });
        }
        Some(Ask::Plan { form, task, .. }) => {
            let plan = Ok(plan(task.get(), None));
            app.answered(Answer::Plan { form, plan });
        }
        Some(Ask::MergePlan { form, .. }) => {
            let plan = Ok(merge_plan());
            app.answered(Answer::MergePlan { form, plan });
        }
        _ => {}
    }
}
