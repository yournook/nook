use nook_protocol::open_terminal::Opened;
use nook_protocol::protocol::Response;
use nook_protocol::task::TaskId;

use super::*;
use crate::app::App;
use crate::console::ShellOf;
use crate::theme::Scheme;

pub(crate) fn shell_of(project: &str, task: Option<u64>) -> ShellOf {
    ShellOf {
        project: name(project),
        task: task.map(|id| TaskId::new(id).unwrap()),
    }
}

/// The keys go to the shell.
pub(crate) fn type_in_shell(app: &mut App, of: ShellOf, size: (u16, u16), output: &str) {
    app.asks.clear();
    app.clock = now();
    app.open_shell(of);
    let opened = Opened {
        was_open: false,
        agent_works: false,
    };
    begin_to_type(app, Response::TerminalOpened(opened), size, output);
}

fn shell_like_the_design(scheme: Scheme, size: (u16, u16), task: Option<u64>) -> App {
    let mut app = shop_board(scheme, size);
    let output = "\x1b[32m~/app\x1b[m \x1b[36mnook/18\x1b[m $ git status --short\r\n \
                  \x1b[31mM\x1b[m src/refund.rs\r\n\
                  \x1b[32m~/app\x1b[m \x1b[36mnook/18\x1b[m $ ";
    type_in_shell(&mut app, shell_of("app", task), size, output);
    app
}

pub(crate) fn shell_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |mut app: App, keys: &str| {
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    let mut beside = shell_like_the_design(scheme, size, Some(18));
    beside.console_event(&Event::Key(control('g')));
    vec![
        ("terminal", shell_like_the_design(scheme, size, Some(18))),
        ("terminal-where", after(shop_board(scheme, size), "!")),
        ("terminal-beside", beside.clone()),
        ("terminal-keys", after(beside, " ")),
        ("terminal-clone", shell_like_the_design(scheme, size, None)),
    ]
}

#[test]
fn the_screens_of_a_terminal_are_as_they_were_decided() {
    crate::golden::golden_screens(shell_screens);
}
