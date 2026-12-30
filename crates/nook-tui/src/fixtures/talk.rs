//! Conversations with an agent, and what it has changed so far.

use std::sync::atomic::Ordering;
use std::time::Duration;

use nook_protocol::changes::{Change, ChangesSoFar, Content, FileSoFar};
use nook_protocol::protocol::{Response, SessionOutput};
use nook_protocol::task::{TaskId, TaskState};
use nook_protocol::terminal::TerminalSize;

use super::*;
use crate::app::App;
use crate::session::{Command, What};
use crate::theme::Scheme;

use ratatui::crossterm::event::MouseEventKind;
use vt100::{Callbacks, Parser};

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
    print(app, output);
}

/// Has the agent of the open conversation print `output` on its screen.
pub(crate) fn print(app: &mut App, output: &(impl AsRef<[u8]> + ?Sized)) {
    let bytes = output.as_ref().to_vec();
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

/// A terminal of its own with all that `parser` has: its screen, the rows above it, how far it
/// is scrolled, and its modes. Only the begin of a sequence whose end has not come is not in it.
pub(crate) fn copy_of<C: Callbacks + Clone>(parser: &Parser<C>) -> Parser<C> {
    let (rows, cols) = parser.screen().size();
    let mut copy = Parser::new_with_callbacks(rows, cols, 0, parser.callbacks().clone());
    // The screen also knows how many rows above it are kept.
    *copy.screen_mut() = parser.screen().clone();
    copy
}

#[test]
fn a_copy_of_the_app_goes_its_own_way() {
    let (size, at) = ((80, 24), (10, 10));
    let mut app = talking_like_the_design(Scheme::Plain, size);
    print(&mut app, &"line\r\n".repeat(200));
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    let screen = |app: &mut App| text(&render(app, size.0, size.1));
    let before = screen(&mut app);
    assert!(before.contains("↓ 3 more"), "{before}");
    let gone = app.spaces.shown().to_follow().gone;

    // It has the rows above the screen too, and how far they were scrolled.
    let mut copy = app.clone();
    assert_eq!(screen(&mut copy), before);
    mouse(&mut copy, MouseEventKind::ScrollUp, at);
    let above = screen(&mut copy);
    assert!(above.contains("↓ 6 more"), "{above}");
    print(&mut copy, "\x1b[2Jonly in the copy");
    drop(copy);

    assert_eq!(screen(&mut app), before);
    assert!(!gone.load(Ordering::Acquire), "its space is still there");
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    assert_eq!(screen(&mut app), above);
}

/// The board of [`like_the_design`] with task 18 in a conversation.
pub(crate) fn talking_like_the_design(scheme: Scheme, size: (u16, u16)) -> App {
    let (mut tasks, mut results) = like_the_design();
    let chosen = tasks.iter_mut().find(|task| task.id.get() == 18);
    let chosen = chosen.unwrap();
    chosen.interactive = true;
    chosen.state = TaskState::Running;
    chosen.state_since = now() - Duration::from_secs(4);
    results.details.task = chosen.clone().into();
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
