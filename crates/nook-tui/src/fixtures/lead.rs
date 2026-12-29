//! The leads of projects and groups: their marks in the list, the row after `i`, and the
//! conversation with one.

use std::path::PathBuf;

use nook_core::project::lead_may::LeadMay;
use nook_core::protocol::{
    ClearedLead, Lead, LeadChange, LeadCopy, LeadKey, LeadMark, LeadState, LeadTask, Request,
    Response, SessionOutput,
};
use nook_core::task::{TaskId, TaskState};
use nook_core::terminal::TerminalSize;

use super::*;
use crate::app::App;
use crate::asker::{Answer, Got, Then, Want};
use crate::lead_talk::{Asked, LeadTalk};
use crate::parts::control;
use crate::session::{Command, Update as SessionUpdate, What};
use crate::theme::Scheme;

/// The lead of the project `name`.
pub(crate) fn of_project(name: &str) -> LeadKey {
    LeadKey::Project(name.parse().unwrap())
}

/// The lead of the group `id`.
pub(crate) fn of_group(id: &str) -> LeadKey {
    LeadKey::Group(id.parse().unwrap())
}

/// The first conversation with a lead that reads these projects, whose program runs.
pub(crate) fn lead_of_projects(labels: &[&str]) -> Lead {
    let copy = |label: &&str| LeadCopy {
        project: "app".parse().unwrap(),
        label: (*label).to_owned(),
        branch: "main".to_owned(),
        commit: Some("1f0c2a9b8d7e6f5a4b3c".to_owned()),
        why: None,
    };
    Lead {
        conversation: 1,
        agent: "claude".to_owned(),
        copies: labels.iter().map(copy).collect(),
        is_running: true,
        still_runs: None,
        said: Vec::new(),
        plans: Vec::new(),
        can_make_tasks: true,
        changes: Vec::new(),
        tasks: Vec::new(),
        may: LeadMay::default(),
        did: Vec::new(),
    }
}

/// A task that a lead has made for `label`.
pub(crate) fn made(number: u64, label: &str, title: &str) -> LeadTask {
    LeadTask {
        id: TaskId::new(number).unwrap(),
        project: "app".parse().unwrap(),
        label: label.to_owned(),
        title: title.to_owned(),
        state: TaskState::Queued,
    }
}

/// A change of `path` that a lead made in the copy of `label`.
pub(crate) fn taken_away(number: u32, label: &str, path: &str) -> LeadChange {
    LeadChange {
        number,
        label: Some(label.to_owned()),
        paths: vec![path.to_owned()],
        more_paths: 0,
        not_compared: None,
        repositories: Vec::new(),
        problems: Vec::new(),
        more_problems: 0,
        files: PathBuf::from(format!("/home/dev/.nook/leads/changes/{number}")),
    }
}

/// What the daemon says once `conversation` is cleared.
pub(crate) fn cleared(conversation: u32) -> ClearedLead {
    ClearedLead {
        conversation,
        said: Vec::new(),
        changes: Vec::new(),
        tasks: Vec::new(),
        did: Vec::new(),
    }
}

pub(crate) fn open_lead(app: &App) -> &LeadTalk {
    app.lead
        .as_ref()
        .expect("a conversation with a lead is open")
}

/// What the daemon is asked about leads, and forgets it with everything else that is asked.
pub(crate) fn lead_asks(app: &mut App) -> Vec<(Then, Request)> {
    let asks = app
        .asks
        .drain(..)
        .filter_map(|ask| match (ask.then, ask.want) {
            (then @ Then::Lead(_), Want::Daemon(request)) => Some((then, *request)),
            _ => None,
        });
    asks.collect()
}

/// Answers the one thing that the daemon is asked about a lead, which is `what`.
#[track_caller]
pub(crate) fn answer_lead(app: &mut App, what: Asked, got: Result<Response, &str>) {
    let mut asks = lead_asks(app);
    let Some((then, request)) = asks.pop() else {
        panic!("not asked to {what:?}: {:?}, {:?}", app.lead, app.bottom);
    };
    assert!(asks.is_empty(), "{asks:?}");
    let is_it = matches!(&then, Then::Lead(about) if about.what == what);
    assert!(is_it, "{request:?} is not to {what:?}");
    let got = got.map(Got::Response).map_err(str::to_owned);
    app.answered(Answer { then, got });
}

/// Has the daemon asked again how the lead stands, as if three seconds had gone by. The clock
/// stays, since each drawing sets it.
pub(crate) fn later(app: &mut App) {
    app.asks.clear();
    let earlier = app.clock - Duration::from_secs(3);
    app.lead.as_mut().unwrap().asked_at = Some(earlier);
    app.settle_lead();
}

/// The text of `screen` without its frames, in one line, so that a sentence is found that has
/// more than one row.
pub(crate) fn in_one_line(screen: &str) -> String {
    let words = screen.split(|char: char| char.is_whitespace() || char == '┃');
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// Tells the app what comes from the terminal of the lead.
pub(crate) fn tell_lead(app: &mut App, what: What) {
    let number = open_lead(app).number;
    app.session(SessionUpdate { number, what });
}

/// Has the program of the lead print `output`.
pub(crate) fn print_lead(app: &mut App, output: &str) {
    let bytes = output.as_bytes().to_vec();
    let output = Response::SessionOutput(SessionOutput { bytes });
    tell_lead(app, What::Message(output));
}

/// The size that the terminal of the lead was asked for with, if it was. Forgets what else was to
/// be done to it.
pub(crate) fn attached(app: &mut App) -> Option<TerminalSize> {
    app.to_session.drain(..).find_map(|command| match command {
        Command::OpenLead { size, .. } => Some(size),
        _ => None,
    })
}

/// Opens the conversation with the lead `of` a project or a group, which stands as `lead` says and
/// prints `output`. The keys go to it.
pub(crate) fn talk_to_lead(
    app: &mut App,
    of: LeadKey,
    size: (u16, u16),
    (lead, output): (Lead, &str),
) {
    app.asks.clear();
    app.clock = now();
    app.open_lead(of);
    answer_lead(app, Asked::Start, Ok(Response::Lead(lead)));
    render(app, size.0, size.1);
    let given = attached(app).expect("nobody attached");
    let number = open_lead(app).number;
    let what = What::Message(Response::SessionResized(given));
    app.session(SessionUpdate { number, what });
    print_lead(app, output);
}

/// Tells the app what the leads do.
pub(crate) fn mark(app: &mut App, marks: &[(LeadKey, LeadState)]) {
    let marks = marks.iter().cloned();
    app.leads = marks.map(|(of, state)| LeadMark { of, state }).collect();
}

/// The projects of the design with a mark of each kind.
pub(crate) fn with_marks(scheme: Scheme) -> App {
    let mut app = grouped(scheme);
    mark(
        &mut app,
        &[
            (of_group("shop"), LeadState::Answered),
            (of_project("app"), LeadState::Waiting),
            (of_project("api"), LeadState::Working),
        ],
    );
    app
}

/// The conversation of the design: the lead of the group `shop` has made a task.
pub(crate) fn lead_like_the_design(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = with_marks(scheme);
    mark(&mut app, &[(of_group("shop"), LeadState::Waiting)]);
    let lead = Lead {
        tasks: vec![made(24, "app", "Check the coupon only once, in api")],
        ..lead_of_projects(&["app", "api"])
    };
    let output = "\x1b[35m>\x1b[m \x1b[2mmake it a task\x1b[m\r\n\r\n\
                  \x1b[35m●\x1b[m I made it a task. It is for app: the change is there. Tell\r\n  \
                  me if it should be another.\r\n\r\n\
                  \x1b[90m────────────────────────────────────────────────────────────\x1b[m\r\n\
                  \x1b[1;35m>\x1b[m ";
    talk_to_lead(&mut app, of_group("shop"), size, (lead, output));
    app
}

pub(crate) fn lead_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |mut app: App, keys: &str| {
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    let mut board = shop_board(scheme, size);
    board.leads = with_marks(scheme).leads;
    let mut noted = lead_like_the_design(scheme, size);
    noted.lead_event(&Event::Key(control('g')));
    let now = Lead {
        said: vec!["A hook of the project is not trusted, so it did not run.".to_owned()],
        changes: vec![taken_away(1, "app", "src/lib.rs")],
        ..open_lead(&noted).lead.clone().unwrap()
    };
    later(&mut noted);
    answer_lead(&mut noted, Asked::Show, Ok(Response::Lead(now)));
    let mut refused = with_marks(scheme);
    refused.open_lead(of_project("website"));
    let why = "no agent of the project can be the lead: it has to be Claude Code or Codex, with \
               `interactive_args` in nook.toml";
    answer_lead(&mut refused, Asked::Start, Err(why));
    let mut gone = noted.clone();
    gone.event(Event::Key(KeyCode::Char('c').into()));
    let said = ClearedLead {
        changes: vec![taken_away(1, "app", "src/lib.rs")],
        tasks: vec![made(24, "app", "Check the coupon only once, in api")],
        ..cleared(1)
    };
    answer_lead(&mut gone, Asked::Clear, Ok(Response::LeadCleared(said)));
    vec![
        ("lead", lead_like_the_design(scheme, size)),
        ("lead-marks", after(with_marks(scheme), "\u{10}")),
        ("lead-who", after(board, "i")),
        ("lead-notes", after(noted.clone(), "d")),
        ("lead-beside", noted.clone()),
        ("lead-keys", after(noted, " ")),
        ("lead-refused", refused),
        ("lead-cleared", gone),
    ]
}

#[test]
fn the_screens_of_a_lead_are_as_they_were_decided() {
    crate::golden::golden_screens(&crate::golden::TWO, lead_screens);
}
