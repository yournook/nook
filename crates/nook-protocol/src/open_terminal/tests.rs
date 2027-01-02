use super::{TerminalOf, TerminalState};
use crate::base::{BaseRefusal, WhyNotUpdated};
use crate::task::TaskId;

fn state(clients: usize, programs: &[&str]) -> TerminalState {
    TerminalState {
        clients,
        programs: programs.iter().map(|name| (*name).to_owned()).collect(),
    }
}

#[test]
fn a_terminal_is_in_use_while_a_client_shows_it_or_a_program_runs() {
    let in_use = |clients, programs: &[&str]| state(clients, programs).in_use();
    assert_eq!(in_use(0, &[]), None);
    let shown = "its terminal is open on a screen";
    assert_eq!(in_use(1, &[]).unwrap(), shown);
    let runs = "vim runs in its terminal";
    assert_eq!(in_use(0, &["vim"]).unwrap(), runs);
    // Whoever reads this can end the program.
    assert_eq!(in_use(2, &["vim"]).unwrap(), runs);
    let more = "vim and 2 more run in its terminal";
    assert_eq!(in_use(0, &["vim", "node", "sh"]).unwrap(), more);
}

#[test]
fn a_client_alone_is_no_program() {
    assert_eq!(state(1, &[]).running(), None);
    assert!(state(0, &["vim"]).running().is_some());
}

#[test]
fn the_name_of_a_program_cannot_change_the_line_that_it_is_in() {
    let name = "vim\n\u{1b}[31m\u{202e}x";
    let said = state(0, &[name]).in_use().unwrap();
    assert!(!said.contains(['\n', '\u{1b}', '\u{202e}']), "{said:?}");
}

#[test]
fn a_terminal_is_offered_where_it_can_help_after_a_refusal() {
    let helps = |why| {
        let branch = "main".to_owned();
        TerminalOf::to_help_after(&BaseRefusal { branch, why }, "app".parse().unwrap())
    };
    let in_the_way = WhyNotUpdated::InTheWay {
        files: vec!["a.rs".to_owned()],
    };
    assert_eq!(helps(in_the_way).unwrap().task, None);
    let task = TaskId::new(18).unwrap();
    let used = helps(WhyNotUpdated::UsedByTask { task });
    assert_eq!(used.unwrap().task, Some(task));
    let detail = "offline".to_owned();
    assert_eq!(helps(WhyNotUpdated::NoAnswer { detail }), None);
}
