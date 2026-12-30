//! The lead of a project: the row after `i`, and the conversation with it.

use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{Request, Response, SessionOutput};
use nook_protocol::terminal::TerminalSize;

use super::*;
use crate::app::App;
use crate::asker::{Answer, Got, Then, Want};
use crate::lead_talk::{Asked, LeadTalk};
use crate::parts::control;
use crate::session::{Command, Update as SessionUpdate, What};
use crate::theme::Scheme;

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

/// Opens the conversation with the lead `of` a project, which prints `output`. The keys go to it.
pub(crate) fn talk_to_lead(app: &mut App, of: ProjectName, size: (u16, u16), output: &str) {
    app.asks.clear();
    app.clock = now();
    app.open_lead(of);
    answer_lead(app, Asked::Start, Ok(Response::LeadStarted));
    render(app, size.0, size.1);
    let given = attached(app).expect("nobody attached");
    tell_lead(app, What::Message(Response::SessionResized(given)));
    print_lead(app, output);
}

/// The conversation of the design: the lead of the project `app` has made a task.
pub(crate) fn lead_like_the_design(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = grouped(scheme);
    let output = "\x1b[35m>\x1b[m \x1b[2mmake it a task\x1b[m\r\n\r\n\
                  \x1b[35m●\x1b[m I ran `nook run`, and task 24 is in the queue. Tell me if it\r\n  \
                  should be another.\r\n\r\n\
                  \x1b[90m────────────────────────────────────────────────────────────\x1b[m\r\n\
                  \x1b[1;35m>\x1b[m ";
    talk_to_lead(&mut app, name("app"), size, output);
    app
}

pub(crate) fn lead_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |mut app: App, keys: &str| {
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    let mut beside = lead_like_the_design(scheme, size);
    beside.lead_event(&Event::Key(control('g')));
    let mut ended = beside.clone();
    tell_lead(&mut ended, What::Message(Response::SessionEnded));
    let mut refused = grouped(scheme);
    refused.open_lead(name("website"));
    let why = "no agent in nook.toml has `interactive_args`";
    answer_lead(&mut refused, Asked::Start, Err(why));
    vec![
        ("lead", lead_like_the_design(scheme, size)),
        ("lead-who", after(shop_board(scheme, size), "i")),
        ("lead-beside", beside.clone()),
        ("lead-keys", after(beside, " ")),
        ("lead-ended", ended),
        ("lead-refused", refused),
    ]
}

#[test]
fn the_screens_of_a_lead_are_as_they_were_decided() {
    crate::golden::golden_screens(lead_screens);
}
