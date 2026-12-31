//! Tasks and screens for the tests. What belongs to one feature is in its module.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_client::clock::{Now, TimeZone};
use nook_protocol::commits::TaskCommit;
use nook_protocol::config::OnFail;
use nook_protocol::event::{
    AgentExtended, CheckOutcome, CheckResult, DiffSummary, Event as Recorded, FileChange,
    IssueChange, RecordedEvent, StateChanged,
};
use nook_protocol::limit_wait::LimitWait;
use nook_protocol::project::{DisplayName, Project, ProjectName};
use nook_protocol::protocol::{Response, Snapshot};
use nook_protocol::queue::{Priority, PrioritySource};
use nook_protocol::retry::auto::AutoRetries;
use nook_protocol::status::{AgentReport, CheckReport, Operations, StepLog, TaskDetails};
use nook_protocol::subscription::Slots;
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_protocol::transition::transitions;

use crate::app::{App, Update};
use crate::canvas::Canvas;
use crate::fixtures::answers::Asked;
pub(crate) use crate::machine::MachineId;
use crate::parts::{Look, control};
use crate::reader::{Piece, Read, Results, Source};
use crate::space::Spaces;
use crate::text::{fit_row, width};
use crate::theme::{Depth, Scheme, Theme};
use crate::ui::{Does, Ui};
use crate::view::draw;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode};
use ratatui::layout::Rect;
use unicode_segmentation::UnicodeSegmentation;

// One line for each feature, sorted by name, and one in `features.rs`.
mod accounts;
mod activity;
pub(crate) mod answers;
mod asked;
mod by_hand;
mod closing;
mod daemon;
mod design;
mod dialogs;
mod earlier;
mod fix;
mod gate;
mod groups;
mod history;
mod input;
mod issue;
mod kept_output;
mod lead;
mod left;
mod limit_wait;
mod look_at;
mod machine;
mod made;
mod new_project;
mod note;
mod operations;
mod project;
mod project_keys;
mod prompt;
mod pull_request;
mod pulled;
mod queue;
mod relations;
mod resume;
mod retry;
mod room;
mod schedule;
mod signals;
mod stop;
mod sync;
mod talk;
mod usage;
mod waits;

mod features;

pub(crate) use by_hand::with_new_commits;
pub(crate) use features::*;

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

/// The design's board, with `overview` on it and chosen.
pub(crate) fn beside_the_design(scheme: Scheme, size: (u16, u16), overview: Task) -> App {
    let (tasks, _) = like_the_design();
    let mut app = app(scheme, tasks);
    let task = overview.id;
    put(&mut app, overview);
    app.spaces.shown_mut().select(task);
    app.settle_details();
    render(&mut app, size.0, size.1);
    app
}

pub(crate) fn changed_state(from: TaskState, to: TaskState) -> StateChanged {
    StateChanged {
        from,
        to,
        reason: "changed".to_owned(),
        decision: None,
        retry: None,
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: None,
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        limit_step: None,
        stopped_by: None,
    }
}

/// The daemon says that the running task `task` is `to` now.
pub(crate) fn to_state(task: u64, to: TaskState) -> Update {
    Update::Message(Response::Event(Box::new(RecordedEvent {
        seq: 2,
        task: id(task),
        recorded_at: UNIX_EPOCH,
        event: Recorded::StateChanged(changed_state(TaskState::Running, to)),
    })))
}

/// The time of every drawing in the tests.
pub(crate) fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(500_000)
}

/// The same, for a person in UTC.
pub(crate) fn here() -> Now<'static> {
    static UTC: TimeZone = TimeZone::UTC;
    Now {
        at: now(),
        zone: &UTC,
    }
}

/// A task that has been in its state for `seconds`.
pub(crate) fn task(id: u64, state: TaskState, reason: &str, seconds: u64) -> Task {
    Task {
        id: TaskId::new(id).unwrap(),
        branch: format!("nook/{id}"),
        worktree: PathBuf::from("/worktree"),
        state,
        reason: reason.to_owned(),
        prompt: Some(format!("Task number {id}\nwith a second line")),
        has_own_prompt: false,
        interactive: false,
        talks: false,
        scope: Vec::new(),
        after: Vec::new(),
        held_back_by: Vec::new(),
        blocked_by: Vec::new(),
        earlier: Vec::new(),
        update_conflict: None,
        priority: Priority::Normal,
        priority_from: PrioritySource::Person,
        turn: None,
        state_since: now() - Duration::from_secs(seconds),
        state_event: 1,
        run_event: 1,
        runs: 1,
        previous_state: None,
        before_resume: None,
        running_check: None,
        waiting_check: None,
        checks_passed: match state {
            TaskState::NeedsReview | TaskState::Passed | TaskState::Merged => Some(true),
            TaskState::Failed => Some(false),
            _ => None,
        },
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
        closed_undecided: false,
        issue: None,
        by_label: false,
        issue_change: IssueChange::default(),
        given_title: None,
        by_hand: None,
        agent: None,
        note: None,
        account: None,
        stopped_at_limit: None,
        retries: AutoRetries::default(),
        limit_wait: LimitWait::default(),
        start_failed: None,
        activity: None,
        no_room: None,
        queue_hold: None,
        stopped_by: None,
        not_closed: None,
    }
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
    let mut spaces = Spaces::new(MachineId::FIRST);
    for name in names {
        spaces.insert(MachineId::FIRST, &project(name), (*name).to_owned());
    }
    spaces
}

/// An app that has one project, `app`, and no task and no message yet.
pub(crate) fn blank_app(scheme: Scheme) -> App {
    let mut app = App::new(
        spaces(&["app"]),
        machines(),
        Theme::new(scheme, Depth::Exact),
    );
    app.here().accounts = no_added_account();
    app
}

/// Tells the app what the daemon says about the shown project.
pub(crate) fn from_daemon(app: &mut App, update: Update) {
    let number = app.spaces.shown().number;
    app.daemon(number, update);
}

/// An app that has the `tasks`, as after a snapshot.
pub(crate) fn app(scheme: Scheme, tasks: Vec<Task>) -> App {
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
pub(crate) fn put(app: &mut App, overview: Task) {
    let mut tasks: Vec<Task> = app.spaces.shown().live.tasks().cloned().collect();
    tasks.retain(|other| other.id != overview.id);
    tasks.push(overview);
    tasks.sort_by_key(|overview| overview.id);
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

/// Draws a part of a screen. Returns the places that it notes.
pub(crate) fn draw_in(
    buffer: &mut Buffer,
    look: Look,
    draw: impl FnOnce(&mut Ui<'_>),
) -> Vec<(Rect, Does)> {
    let mut hits = Vec::new();
    draw(&mut Ui {
        canvas: Canvas::new(buffer),
        look,
        hits: &mut hits,
    });
    hits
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
pub(crate) fn results(overview: &Task) -> Results {
    let run = AgentReport {
        run: 1,
        agent: "claude".to_owned(),
        account: None,
        has_account: false,
        resumed: false,
        prompt: overview.prompt.clone(),
        agent_prompt: overview.prompt.clone(),
        added: AgentExtended::default(),
        fix: Vec::new(),
        last_message: None,
        note: None,
        issue: None,
        session: None,
        operations: Operations::default(),
    };
    let details = TaskDetails {
        task: overview.clone().into(),
        worktree: PathBuf::from("/worktree"),
        agent: Some("claude".to_owned()),
        interactive: false,
        prompt: overview.prompt.clone(),
        scope: Vec::new(),
        agent_prompt: overview.prompt.clone(),
        agent_runs: vec![run],
        asked: { overview.prompt.iter() }
            .map(|text| asked_for(text, 1))
            .collect(),
        start: None,
        commit: None,
        runs: 1,
        back_in_run: None,
        settled_in_run: None,
        began_again: Vec::new(),
        stops: 0,
        cannot_resume: None,
        if_resumed: None,
        gate_runs_since: None,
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
        issue_write_failed: None,
        issue: overview.issue.clone(),
        issue_change: overview.issue_change.clone(),
        update_conflict: overview.update_conflict.clone(),
        other_verdict: None,
        left_running: Vec::new(),
        pulled: Vec::new(),
        made_by_setup: Vec::new(),
        commits_by_hand: Vec::new(),
        has_base_commits: false,
        worktree_now: None,
        kept_output: Vec::new(),
        logs: vec![log("setup", "setup", true), log("agent", "agent", true)],
    };
    Results {
        details: Box::new(details),
        commits: Ok(Vec::new()),
        running_gate: None,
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
        is_new: false,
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
        command: None,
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
            timeout: Duration::from_mins(10),
            taken_from: None,
            went_on: false,
            ran_no_test: false,
        },
    });
    results
}

/// Opens the details of the selected task of `app` and answers with `results`
/// and with the texts that `read` gives.
pub(crate) fn open(app: &mut App, results: Results, read: &dyn Fn(&Source) -> [String; 2]) {
    app.open_details();
    app.settle_details();
    give_results(app, results);
    answer(app, read);
}

pub(crate) fn give_results(app: &mut App, mut results: Results) {
    if let Some(overview) = app.spaces.shown().live.task(results.details.task.id) {
        with_needs(overview, &mut results.details);
    }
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
        Source::Log { step } => {
            ["stdout", "stderr"].map(|stream| format!("the output in /logs/{step}.{stream}\n"))
        }
        Source::Operations { run } => [
            format!("  command   operations in /logs/run-{run}/agent.operations\n"),
            String::new(),
        ],
        Source::History => panic!("the history is no text"),
    }
}

fn by_id(tasks: &mut [Task], id: u64) -> &mut Task {
    let found = tasks.iter_mut().find(|task| task.id.get() == id);
    found.unwrap()
}

/// Presses a key for each of `keys`, where `\u{14}` is `ctrl+t` and `\u{10}` is `ctrl+p`, as
/// terminals send them, and `\u{19}` is down, and gives a dialog that asks for them the agents
/// of a `nook.toml`, or what a pull request would be.
pub(crate) fn press_keys(app: &mut App, keys: &str) {
    for key in keys.chars() {
        let key = match key {
            '\t' => KeyCode::Tab.into(),
            '\u{10}' => control('p'),
            '\u{13}' => control('s'),
            '\u{14}' => control('t'),
            '\u{15}' => control('u'),
            '\n' => KeyCode::Enter.into(),
            '\u{19}' => KeyCode::Down.into(),
            key => KeyCode::Char(key).into(),
        };
        app.event(Event::Key(key));
    }
    if let Some((form, asked)) = app.asks.pop().map(answers::asked)
        && matches!(
            asked,
            Asked::Repositories
                | Asked::Agents
                | Asked::Issues
                | Asked::Fix(..)
                | Asked::Resume(..)
                | Asked::PullRequest(..)
                | Asked::Merge(..)
        )
    {
        app.answered(answers::granted(app, form, asked));
    }
}
