use nook_protocol::protocol::{Request, Response, SessionOutput};
use nook_protocol::terminal::TerminalSize;

use super::*;
use crate::app::App;
use crate::asker::{Answer, Got, Then, Want};
use crate::console::{Asked, Console};
use crate::parts::control;
use crate::project_group::Entry;
use crate::session::{Command, Update as SessionUpdate, What};
use crate::theme::Scheme;

pub(crate) fn open_lead(app: &App) -> &Console {
    app.console
        .as_ref()
        .expect("a conversation with a lead is open")
}

/// Forgets everything else that is asked.
pub(crate) fn lead_asks(app: &mut App) -> Vec<(Then, Request)> {
    let asks = app
        .asks
        .drain(..)
        .filter_map(|ask| match (ask.then, ask.want) {
            (then @ Then::Console(_), Want::Daemon(_, request)) => Some((then, *request)),
            _ => None,
        });
    asks.collect()
}

/// Fails unless `what` is the only thing that is asked about a lead.
#[track_caller]
pub(crate) fn answer_lead(app: &mut App, what: Asked, got: Result<Response, &str>) {
    let mut asks = lead_asks(app);
    let Some((then, request)) = asks.pop() else {
        panic!("not asked to {what:?}: {:?}, {:?}", app.console, app.bottom);
    };
    assert!(asks.is_empty(), "{asks:?}");
    let is_it = matches!(&then, Then::Console(about) if about.what == what);
    assert!(is_it, "{request:?} is not to {what:?}");
    let got = got.map(Got::Response).map_err(str::to_owned);
    app.answered(Answer { then, got });
}

/// Leaves out the frames, so that a sentence is found that has more than one row.
pub(crate) fn in_one_line(screen: &str) -> String {
    let words = screen.split(|char: char| char.is_whitespace() || char == '┃');
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

pub(crate) fn tell_lead(app: &mut App, what: What) {
    let number = open_lead(app).number;
    app.session(SessionUpdate { number, what });
}

pub(crate) fn print_lead(app: &mut App, output: &str) {
    let bytes = output.as_bytes().to_vec();
    let output = Response::SessionOutput(SessionOutput { bytes });
    tell_lead(app, What::Message(output));
}

/// Forgets what else was to be done to the terminal.
pub(crate) fn attached(app: &mut App) -> Option<TerminalSize> {
    app.to_session.drain(..).find_map(|command| match command {
        Command::OpenConsole { size, .. } => Some(size),
        _ => None,
    })
}

/// The keys go to the conversation.
pub(crate) fn talk_to_lead(app: &mut App, of: impl Into<Entry>, size: (u16, u16), output: &str) {
    app.asks.clear();
    app.clock = now();
    app.open_lead(of);
    let projects = Vec::new();
    begin_to_type(app, Response::LeadStarted { projects }, size, output);
}

/// The daemon has `started` what was asked for, and the program prints `output`.
pub(crate) fn begin_to_type(app: &mut App, started: Response, size: (u16, u16), output: &str) {
    answer_lead(app, Asked::Start, Ok(started));
    render(app, size.0, size.1);
    let given = attached(app).expect("nobody attached");
    tell_lead(app, What::Message(Response::SessionResized(given)));
    print_lead(app, output);
    tell_lead(app, What::Message(Response::SessionCaughtUp));
}

/// The lead of the project `app` has made a task.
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
    beside.console_event(&Event::Key(control('g')));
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
