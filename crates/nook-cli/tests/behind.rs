//! Tests of `nook task behind`, and of the offer after `nook task drop` and `nook task clean`,
//! through the binary and the daemon.

mod common;

use std::process::{Command, Output, Stdio};

use common::{LONG, StopDaemon};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::TaskState::{self, Cleaned, Dropped, Preparing, Queued, Waiting};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, TestRepo, stderr_of, stdout_of, wait_until,
    wait_until_exists,
};

/// The registered project `app`. Task 1 is given up, or will be. Tasks 2 and 3 wait for it, and
/// task 4 for task 2. Task 5 waits for nothing and prepares for as long as the test runs, as
/// each other one that starts.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// Task 1 has stopped, and is not dropped yet.
    fn stopped(slots: u32) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let never = wait_until_exists(&format!("\"{}/never\"", home.path().display()));
        repo.write_nook_toml(&format!(
            "max_parallel = {slots}\n[[agent]]\nname = \"fake\"\ncommand = \"/usr/bin/true\"\n\
             [worktree]\nsetup = '''test -e ../fails || {{ {never}; }}'''\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let fixture = Self { home, repo };
        for args in [
            &["Add the table"][..],
            &["Use the table", "--after", "1"],
            &["Show the table", "--after", "1"],
            &["Write the guide", "--after", "2"],
            &["Something else"],
        ] {
            fixture.nook(&[&["run"], args].concat(), 0);
        }
        fixture.nook(&["task", "stop", "1"], 0);
        fixture
    }

    /// Task 1 is dropped.
    fn new(slots: u32) -> Self {
        let fixture = Self::stopped(slots);
        fixture.nook(&["task", "drop", "1"], 0);
        fixture.wait_for(&[Dropped, Waiting, Waiting, Waiting, Preparing]);
        fixture
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self.command(args).stdin(Stdio::null()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    /// `nook` with `args` in a terminal that shows `text`.
    #[track_caller]
    fn asks(&self, args: &[&str], text: &str) -> Terminal {
        let size = TerminalOptions::default().size(60, 132);
        let terminal = Terminal::spawn(self.command(args), &size);
        terminal.wait_for_text(LONG, text);
        terminal
    }

    fn states(&self) -> Vec<TaskState> {
        let project = "app".parse().expect("the name is valid");
        let store = EventStore::open(&NookDir::new(self.home.nook_dir()), &project);
        let tasks = store.expect("the store should open").tasks();
        let tasks = tasks.expect("the tasks should be read");
        tasks.into_iter().map(|task| task.state).collect()
    }

    #[track_caller]
    fn wait_for(&self, expected: &[TaskState]) {
        wait_until(LONG, || {
            let states = self.states();
            (states == expected).then_some(()).ok_or(states)
        });
    }
}

/// `terminal` ends well after it was sent `keys`, and shows `text` then.
#[track_caller]
fn ends_with(mut terminal: Terminal, keys: &[u8], text: &str) -> String {
    terminal.send(keys);
    assert!(
        terminal.wait_for_exit(LONG).success(),
        "{}",
        terminal.screen_text()
    );
    terminal.wait_for_text(LONG, text);
    terminal.screen_text()
}

const BEHIND: [&str; 3] = ["task", "behind", "1"];
const LIST: &str = "\
These wait for task 1 and never start by themselves:
task  waits            title
2     for it           Use the table
3     for it           Show the table
4     through another  Write the guide
";
const WHICH: &str = "Which way? Only enter changes nothing.";

#[test]
fn without_a_terminal_the_tasks_behind_are_named_and_only_yes_changes_them() {
    let fixture = Fixture::stopped(9);
    let _stop = StopDaemon(&fixture.home);

    let dropped = stdout_of(&fixture.nook(&["task", "drop", "1"], 0));

    let says = "\nstill waiting for it: tasks 2, 3, 4; plan them again with `nook task behind 1`\n";
    assert!(dropped.ends_with(says), "{dropped}");
    let ways = "\
--do-not-wait         do not wait       takes task 1 away from tasks 2, 3, with task 4 still behind
--wait-for <TASK_ID>  wait for another  makes tasks 2, 3 wait for another task instead, with task 4 still behind
--drop-all            drop them all     drops tasks 2, 3, 4
";
    let shown = fixture.nook(&BEHIND, 0);
    assert_eq!(stdout_of(&shown), format!("{LIST}{ways}"));

    let refused = fixture.nook(&[&BEHIND[..], &["--drop-all"]].concat(), 1);
    assert_eq!(stdout_of(&refused), LIST);
    assert_eq!(
        stderr_of(&refused),
        "Error: changed nothing: this drops tasks 2, 3, 4, so without a terminal it needs `--yes`\n"
    );
    let before = [Dropped, Waiting, Waiting, Waiting, Preparing];
    assert_eq!(fixture.states(), before);

    let changed = fixture.nook(&[&BEHIND[..], &["--drop-all", "--yes"]].concat(), 0);
    assert_eq!(
        stdout_of(&changed),
        "dropped task 2, which was waiting\n\
         dropped task 3, which was waiting\n\
         dropped task 4, which was waiting\n"
    );
    let after = [Dropped, Dropped, Dropped, Dropped, Preparing];
    assert_eq!(fixture.states(), after);
    let nothing = fixture.nook(&BEHIND, 0);
    assert_eq!(stdout_of(&nothing), "no task waits for task 1\n");
}

#[test]
fn what_does_not_wait_anymore_starts_or_is_queued_and_the_chain_goes_on_behind_it() {
    let fixture = Fixture::new(2);
    let _stop = StopDaemon(&fixture.home);

    let changed = fixture.nook(&[&BEHIND[..], &["--do-not-wait", "--yes"]].concat(), 0);

    assert_eq!(
        stdout_of(&changed),
        "changed task 2, which started\nchanged task 3, which is queued\n"
    );
    let after = [Dropped, Preparing, Queued, Waiting, Preparing];
    assert_eq!(fixture.states(), after);
}

#[test]
fn they_wait_for_another_task_that_must_be_open_and_not_behind_them() {
    let fixture = Fixture::new(9);
    let _stop = StopDaemon(&fixture.home);
    let wait_for = |other| [&BEHIND[..], &["--wait-for", other, "--yes"]].concat();

    for (other, says) in [
        ("9", "there is no task 9 in this project"),
        ("1", "only an open task can be waited for"),
        ("4", "wait for each other in a circle"),
    ] {
        // Nobody is asked to confirm what cannot be done.
        for args in [&wait_for(other)[..], &wait_for(other)[..5]] {
            let refused = fixture.nook(args, 1);
            let said = stderr_of(&refused);
            assert!(said.contains(says) && !said.contains("--yes"), "{said}");
            assert_eq!(stdout_of(&refused), "");
        }
        let same = [Dropped, Waiting, Waiting, Waiting, Preparing];
        assert_eq!(fixture.states(), same);
    }
    // Two ways at once, and an answer without a way.
    fixture.nook(&[&wait_for("5")[..], &["--drop-all"]].concat(), 2);
    fixture.nook(&[&BEHIND[..], &["--yes"]].concat(), 2);

    let changed = fixture.nook(&wait_for("5"), 0);
    assert_eq!(
        stdout_of(&changed),
        "changed task 2, which waits for task 5 (preparing)\n\
         changed task 3, which waits for task 5 (preparing)\n"
    );
}

#[test]
fn a_task_that_was_dropped_before_it_ran_and_retried_is_dropped_with_the_others() {
    let fixture = Fixture::new(9);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["task", "drop", "3"], 0);
    fixture.nook(&["task", "retry", "3"], 0);
    fixture.wait_for(&[Dropped, Waiting, Waiting, Waiting, Preparing]);

    // Nook can still be at work on the worktree of task 5, or look for what task 3 left.
    let said = wait_until(LONG, || {
        let mut drop_all = fixture.command(&[&BEHIND[..], &["--drop-all", "--yes"]].concat());
        let output = drop_all.output().expect("nook should run");
        let said = stderr_of(&output);
        if said.contains("try again in a moment") {
            return Err(said);
        }
        assert!(output.status.success(), "{output:?}");
        Ok(stdout_of(&output))
    });

    assert!(
        said.contains("dropped task 3, which was waiting\n"),
        "{said}"
    );
    let after = [Dropped, Dropped, Dropped, Dropped, Preparing];
    assert_eq!(fixture.states(), after);
}

#[test]
fn after_a_drop_in_a_terminal_the_user_is_asked_for_a_way_and_can_leave_it() {
    let fixture = Fixture::stopped(9);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.asks(&["task", "drop", "1"], WHICH);
    let shown = terminal.screen_text();
    let ways = "\
x         do not wait       takes task 1 away from tasks 2, 3, with task 4 still behind
w <task>  wait for another  makes tasks 2, 3 wait for another task instead, with task 4 still behind
d         drop them all     drops tasks 2, 3, 4
";
    assert!(shown.contains(&format!("{LIST}{ways}{WHICH}")), "{shown}");

    // What Nook does not understand is asked again, and a mistake is told.
    terminal.send(b"maybe\rw\rw four\rw 4\r");
    terminal.wait_for_text(LONG, "changed nothing: ");
    terminal.wait_for_text(LONG, "in a circle");
    // Only enter means no for this question.
    terminal.send(b"D\r");
    terminal.wait_for_text(LONG, "This drops tasks 2, 3, 4. Go on? [y/N]");
    ends_with(terminal, b"what\r\r", "[y/N] changed nothing");
    let same = [Dropped, Waiting, Waiting, Waiting, Preparing];
    assert_eq!(fixture.states(), same);

    let shown = ends_with(fixture.asks(&BEHIND, WHICH), b"\r", "changed nothing");
    assert!(!shown.contains("Go on?"), "{shown}");
    // The end of the input is no answer.
    ends_with(fixture.asks(&BEHIND, WHICH), b"\x04", "changed nothing");
    assert_eq!(fixture.states(), same);

    let said = ends_with(fixture.asks(&BEHIND, WHICH), b"w 5\r", "changed task 3");
    assert!(!said.contains("Go on?"), "{said}");
    assert!(
        said.contains("changed task 2, which waits for task 5"),
        "{said}"
    );
}

#[test]
fn a_chosen_way_takes_the_task_away_or_drops_them_all_after_a_question() {
    let fixture = Fixture::new(9);
    let _stop = StopDaemon(&fixture.home);
    let said = ends_with(fixture.asks(&BEHIND, WHICH), b"x\r", "changed task 3");
    assert!(!said.contains("Go on?"), "{said}");
    let states = fixture.states();
    assert_eq!(states[1..], [Preparing, Preparing, Waiting, Preparing]);

    // Task 4 is behind task 2 alone.
    fixture.nook(&["task", "stop", "2"], 0);
    let terminal = fixture.asks(&["task", "drop", "2"], WHICH);
    terminal.send(b"d\r");
    terminal.wait_for_text(LONG, "This drops task 4. Go on? [y/N]");
    ends_with(terminal, b"y\r", "dropped task 4, which was waiting");
    assert_eq!(fixture.states()[3], Dropped);
}

#[test]
fn a_way_that_was_given_is_confirmed_once_in_a_terminal() {
    let fixture = Fixture::new(9);
    let _stop = StopDaemon(&fixture.home);
    let free = [&BEHIND[..], &["--do-not-wait"]].concat();
    let question = "This takes task 1 away from tasks 2, 3, with task 4 still behind. Go on? [Y/n]";
    let same = [Dropped, Waiting, Waiting, Waiting, Preparing];

    let terminal = fixture.asks(&free, question);
    assert!(terminal.screen_text().starts_with(LIST));
    ends_with(terminal, b"no\r", "changed nothing");
    let mut terminal = fixture.asks(&free, question);
    terminal.send(b"\x04");
    assert_eq!(terminal.wait_for_exit(LONG).code(), Some(1));
    terminal.wait_for_text(LONG, "changed nothing: the input ended without an answer");
    assert_eq!(fixture.states(), same);

    let size = TerminalOptions::default().size(40, 132);
    let drop_all = fixture.command(&[&BEHIND[..], &["--drop-all"]].concat());
    let terminal = Terminal::spawn(drop_all, &size);
    terminal.wait_for_text(LONG, "This drops tasks 2, 3, 4. Go on? [y/N]");
    ends_with(terminal, b"n\r", "changed nothing");
    assert_eq!(fixture.states(), same);

    ends_with(
        fixture.asks(&free, question),
        b"\r",
        "changed task 3, which started",
    );
    // With the option, there is no question that would wait for an answer.
    fixture.nook(&["task", "stop", "2"], 0);
    fixture.nook(&["task", "drop", "2"], 0);
    let said = "dropped task 4, which was waiting";
    let mut terminal = fixture.asks(&["task", "behind", "2", "--drop-all", "--yes"], said);
    assert!(terminal.wait_for_exit(LONG).success());
    assert_eq!(terminal.screen_text(), said);
}

#[test]
fn if_other_tasks_wait_when_the_answer_comes_nothing_changes_and_they_are_shown_anew() {
    let fixture = Fixture::new(9);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.asks(&BEHIND, WHICH);
    fixture.nook(&["task", "drop", "3"], 0);

    terminal.send(b"x\r");

    terminal.wait_for_text(LONG, "changed nothing: other tasks wait now");
    let ways = "takes task 1 away from task 2, with task 4 still behind";
    terminal.wait_for_text(LONG, ways);
    assert_eq!(fixture.states()[1..4], [Waiting, Dropped, Waiting]);
    // The other client takes the rest away.
    fixture.nook(&[&BEHIND[..], &["--drop-all", "--yes"]].concat(), 0);
    ends_with(terminal, b"x\r", "no task waits for task 1");
}

#[test]
fn an_offer_without_an_answer_is_only_a_warning_because_the_drop_is_done() {
    let fixture = Fixture::stopped(9);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.asks(&["task", "drop", "1"], WHICH);
    terminal.send(b"d\r");
    terminal.wait_for_text(LONG, "Go on? [y/N]");

    let warning = "warning: about the tasks that wait for task 1: changed nothing: the input \
                   ended without an answer";
    ends_with(terminal, b"\x04", warning);

    let states = [Dropped, Waiting, Waiting, Waiting, Preparing];
    assert_eq!(fixture.states(), states);
}

#[test]
fn there_is_no_question_unless_both_the_input_and_the_output_are_a_terminal() {
    let fixture = Fixture::new(9);
    let _stop = StopDaemon(&fixture.home);
    for elsewhere in ["| cat", "< /dev/null"] {
        let mut command = fixture.home.command("/bin/sh");
        let line = format!("'{}' task behind 1 {elsewhere}", env!("CARGO_BIN_EXE_nook"));
        command.args(["-c", &line]).current_dir(fixture.repo.path());
        let mut terminal = Terminal::spawn(command, &TerminalOptions::default().size(40, 132));

        assert!(terminal.wait_for_exit(LONG).success(), "{elsewhere}");

        terminal.wait_for_text(LONG, "--drop-all");
        assert!(!terminal.screen_text().contains(WHICH), "{elsewhere}");
    }
}

#[test]
fn a_cleaned_task_offers_the_same_and_one_with_nothing_behind_it_says_nothing() {
    let fixture = Fixture::stopped(9);
    let _stop = StopDaemon(&fixture.home);

    let cleaned = stdout_of(&fixture.nook(&["task", "clean", "1"], 0));

    assert!(
        cleaned.contains("\nstill waiting for it: tasks 2, 3, 4; "),
        "{cleaned}"
    );
    assert_eq!(fixture.states()[0], Cleaned);
    let dropped = stdout_of(&fixture.nook(&["task", "drop", "3"], 0));
    assert!(!dropped.contains("waiting"), "{dropped}");
    // Task 5 can still pass, so what waits for it needs nobody.
    let said = stderr_of(&fixture.nook(&["task", "behind", "5"], 1));
    assert!(said.contains("task 5 is preparing"), "{said}");
}
