//! Tests of conversations with an interactive agent in the terminal UI, on a
//! pseudo-terminal, against a real daemon and fake agents.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{
    Modes, SettingsRecord, TempHome, Terminal, TerminalOptions, TestRepo, wait_until,
    wait_until_exists, wait_with_traps, write_executable,
};

/// The rows and the columns of the terminal of the user.
const SIZE: (u16, u16) = (40, 132);

/// The registered project `app` with an interactive agent and one gate, which waits
/// until the record `checked` is there. Nothing is pushed, because the repository has no
/// remote, and the failure would take the place of the result on the screen.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `script` is what the agent runs. `$records` in it is a directory outside of
    /// the worktree.
    fn new(script: &str) -> Self {
        let home = TempHome::new();
        let agent = home.path().join("agent.sh");
        let records = home.path().join("records");
        fs::create_dir(&records).expect("the directory should be created");
        let records = records.display();
        let script = format!("#!/bin/sh\nset -eu\nrecords='{records}'\n{script}");
        write_executable(&agent, &script);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\ninteractive_args = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\n\
             command = \"{}; test -e added\"\n\
             [pull_request]\nauto = false\n",
            agent.display(),
            wait_until_exists(&format!("{records}/checked"))
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    /// Starts the daemon.
    fn daemon(&self) -> StopDaemon<'_> {
        let output = self.command(&["daemon", "start"]).output();
        let output = output.expect("nook should run");
        assert!(output.status.success(), "{output:?}");
        StopDaemon(&self.home)
    }

    /// Starts the terminal UI, and from there a task with a conversation.
    fn talk(&self) -> Terminal {
        let options = TerminalOptions::default().size(SIZE.0, SIZE.1);
        let options = options.env("COLORTERM", "truecolor");
        let terminal = Terminal::spawn(self.command(&[]), &options);
        begin(&terminal);
        terminal
    }

    fn state(&self) -> TaskState {
        let nook = NookDir::new(self.home.nook_dir());
        let project = "app".parse().expect("the name is valid");
        let store = EventStore::open(&nook, &project).expect("the store should open");
        let id = TaskId::new(1).expect("the ID is valid");
        store.task(id).expect("the task should be read").state
    }

    fn record(&self, name: &str) -> PathBuf {
        self.home.path().join("records").join(name)
    }

    /// Writes the record `name`, for which something waits.
    fn release(&self, name: &str) {
        fs::write(self.record(name), "").expect("the file is written");
    }

    /// The record `name`, once it is there.
    fn recorded(&self, name: &str) -> Vec<u8> {
        wait_until(LONG, || fs::read(self.record(name)))
    }
}

/// Starts a task with a conversation in the dialog for a new task.
fn begin(terminal: &Terminal) {
    terminal.wait_for_text(LONG, "No open tasks.");
    terminal.send(b"n");
    terminal.wait_for_text(LONG, " fake ");
    terminal.send(b"\t\t ");
    terminal.wait_for_text(LONG, "[x] Talk with the agent");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "other keys go to the agent");
}

#[test]
fn a_task_that_has_stopped_is_talked_about_again_with_i() {
    let script = format!(
        "if [ $# = 0 ]; then {}echo one > added; exit; fi\n\
         echo \"$1\" > \"$records/part\"; mv \"$records/part\" \"$records/told\"\n\
         echo 'I have read it'\nread -r line\necho \"$line\" > added\n",
        wait_for("end")
    );
    let fixture = Fixture::new(&script);
    fixture.release("checked");
    let _stop = fixture.daemon();
    let terminal = fixture.talk();
    fixture.release("end");
    terminal.wait_for_text(LONG, "✓ ready  every check passed");

    terminal.send(b"i");

    terminal.wait_for_text(LONG, "I have read it");
    let told = String::from_utf8(fixture.recorded("told")).expect("it is UTF-8");
    assert!(told.contains("passed: every check passed"), "{told}");
    // The gate waits again, so that the result of the first time is gone from the screen
    // before the second one is waited for.
    fs::remove_file(fixture.record("checked")).expect("the record is there");
    terminal.send(b"two\r");
    terminal.wait_for_text(LONG, "the gates run  gate 1 of 1: test");
    fixture.release("checked");
    terminal.wait_for_text(LONG, "✓ ready  every check passed");
    let show = ["show", "nook/1:added"];
    assert_eq!(fixture.repo.git(&show).trim(), "two");
}

/// An agent that waits for the record `name`, as a line of its script.
fn wait_for(name: &str) -> String {
    wait_until_exists(&format!("\"$records/{name}\"")) + "\n"
}

#[test]
fn the_agent_draws_in_the_ui_and_gets_every_key_and_the_pasted_text() {
    let keys = "\x1b[A\x1b[B\x1b[C\x1b[D\x03";
    let paste = "\x1b[200~one\rtwo\x1b[201~";
    let wanted = format!("{keys}{paste}\x1b");
    let script = format!(
        "stty raw -echo\n\
         printf '\\033[2J\\033[?2004h\\033[3;5H\\033[38;2;1;2;3mred\\033[m 検索\\033[6;7H'\n\
         head -c {} > \"$records/part\"\n\
         mv \"$records/part\" \"$records/typed\"\n\
         printf 'got it'\n{}",
        wanted.len(),
        wait_for("end")
    );
    let fixture = Fixture::new(&script);
    let _stop = fixture.daemon();
    let terminal = fixture.talk();

    terminal.wait_for_text(LONG, "red 検索");
    // The area of the agent begins in the cell (6, 6).
    terminal.wait_for(LONG, |screen| {
        let cell = screen.cell(6 + 2, 6 + 4)?;
        let is_there = cell.contents() == "r" && cell.fgcolor() == vt100::Color::Rgb(1, 2, 3);
        (is_there && screen.cursor_position() == (6 + 5, 6 + 6)).then_some(())
    });
    terminal.send(keys.as_bytes());
    terminal.send(b"\x1b[200~one\ntwo\x1b[201~");
    // Last, because anything after it would make it another key.
    terminal.send(b"\x1b");

    let received = fixture.recorded("typed");
    assert_eq!(String::from_utf8_lossy(&received), wanted);
    terminal.wait_for_text(LONG, "got it");
    fixture.release("end");
}

#[test]
fn the_agent_goes_on_while_the_user_is_in_the_list_and_both_meet_again() {
    let script = format!(
        "echo \"first from $$\"\necho a > added\n{}echo \"second from $$\"\nread -r line\n\
         echo \"$line\" > \"$records/part\"\nmv \"$records/part\" \"$records/line\"\n",
        wait_for("left")
    );
    let fixture = Fixture::new(&script);
    let _stop = fixture.daemon();
    let terminal = fixture.talk();
    terminal.wait_for_text(LONG, "first from ");
    terminal.wait_for_text(LONG, "your turn, 1 file changed");

    terminal.send(b"\x07q");
    terminal.wait_for_text(LONG, "The agent of task 1 is still there.");
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "enter open");
    assert_eq!(fixture.state(), TaskState::Running);
    fixture.release("left");
    terminal.send(b"i");
    terminal.wait_for_text(LONG, "second from ");

    let screen = terminal.screen_text();
    let process = |text: &str| {
        let (_, after) = screen.split_once(text).expect("it is on the screen");
        after.split_whitespace().next().map(str::to_owned)
    };
    assert_eq!(process("first from "), process("second from "), "{screen}");
    terminal.send(b"hello\r");
    assert_eq!(fixture.recorded("line"), b"hello\n");
}

#[test]
fn the_agent_has_the_size_of_its_area_in_the_ui() {
    let script = "report() { echo \"size $(stty size)\"; }\n\
                  trap report WINCH\nreport\n";
    let waits = wait_with_traps(&wait_until_exists("\"$records/end\""));
    let fixture = Fixture::new(&format!("{script}{waits}\n"));
    let _stop = fixture.daemon();
    let terminal = fixture.talk();

    // Its area is 12 rows lower than the screen and has half of the columns.
    terminal.wait_for_text(LONG, "size 28 61");
    terminal.resize(30, 104);
    terminal.wait_for_text(LONG, "size 18 46");
    // Below 100 columns the frame is larger, and the changes are not beside it.
    terminal.resize(24, 80);
    terminal.wait_for_text(LONG, "size 14 74");
    fixture.release("end");
}

#[test]
fn each_change_of_the_agent_is_shown_without_a_key() {
    let script = [
        ("write", "echo hello > added; echo gone > short"),
        ("change", "echo again >> added; echo '# more' >> nook.toml"),
        ("commit", "git add --all; git commit -q -m one"),
        ("delete", "rm short nook.toml"),
    ]
    .map(|(record, does)| format!("{}{does}\n", wait_for(record)))
    .concat();
    let fixture = Fixture::new(&format!("{script}{}", wait_for("end")));
    let _stop = fixture.daemon();
    let terminal = fixture.talk();
    terminal.wait_for_text(LONG, "Nothing has changed yet.");

    fixture.release("write");
    terminal.wait_for_text(LONG, "changes so far  2 files");
    terminal.wait_for_text(LONG, "A added  +1 -0");
    terminal.wait_for_text(LONG, "+hello");
    terminal.wait_for_text(LONG, "A short  +1 -0");

    fixture.release("change");
    terminal.wait_for_text(LONG, "A added  +2 -0");
    terminal.wait_for_text(LONG, "+again");
    terminal.wait_for_text(LONG, "M nook.toml  +1 -0");

    // What is committed stays, and goes on from there.
    fixture.release("commit");
    wait_until(LONG, || {
        let commits = fixture.repo.git(&["rev-list", "--count", "main..nook/1"]);
        (commits.trim() == "1").then_some(()).ok_or(commits)
    });
    fixture.release("delete");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let shown = [
            "changes so far  2 files",
            "A added  +2 -0",
            "D nook.toml  +0 -",
        ];
        let is_there = shown.iter().all(|shown| text.contains(shown));
        (is_there && !text.contains("short")).then_some(())
    });
    fixture.release("end");
}

#[test]
fn a_huge_file_and_ignored_ones_do_not_stop_the_ui_which_says_what_is_missing() {
    // Only the size of the file is set, because writing it can take longer than the test waits.
    let script = "echo secret > ignored; mkdir out; echo secret > out/a\n\
                  dd if=/dev/zero of=huge bs=1048576 count=0 seek=100 2> /dev/null\n\
                  echo small > added\n\
                  while read -r line; do echo \"got $line\"; done\n";
    let fixture = Fixture::new(script);
    fixture.repo.write(".gitignore", "ignored\nout/\n");
    fixture.repo.commit("ignore files");
    let _stop = fixture.daemon();
    let terminal = fixture.talk();

    terminal.wait_for_text(LONG, "A huge  not shown: too large with 100 MB");
    terminal.wait_for_text(LONG, "+small");
    terminal.wait_for_text(LONG, "Files that Git ignores are not shown.");
    let screen = terminal.screen_text();
    assert!(screen.contains("changes so far  2 files"), "{screen}");
    assert!(
        !screen.contains("ignored") && !screen.contains("out/"),
        "{screen}"
    );
    terminal.send(b"a message\r");
    terminal.wait_for_text(LONG, "got a message");
}

#[test]
fn d_switches_to_the_changes_on_a_narrow_screen() {
    let script = "report() { echo \"size $(stty size)\"; }\n\
                  trap report WINCH\nreport\necho hello > added\n";
    let waits = wait_with_traps(&wait_until_exists("\"$records/end\""));
    let fixture = Fixture::new(&format!("{script}{waits}\n"));
    let _stop = fixture.daemon();
    let terminal = fixture.talk();
    terminal.resize(24, 80);
    // The agent gets this size once the UI has drawn the narrow screen.
    terminal.wait_for_text(LONG, "size 14 74");
    assert!(!terminal.screen_text().contains("+hello"));

    terminal.send(b"\x07d");

    terminal.wait_for_text(LONG, "A added  +1 -0");
    terminal.wait_for_text(LONG, "+hello");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("size 14 74")).then_some(())
    });
    terminal.send(b"d");
    terminal.wait_for_text(LONG, "size 14 74");
    fixture.release("end");
}

#[test]
fn after_the_agent_exits_or_is_finished_the_checks_and_the_result_are_shown() {
    for by_key in [false, true] {
        let script = format!("echo a > added\necho ready\n{}", wait_for("exit"));
        let fixture = Fixture::new(&script);
        let _stop = fixture.daemon();
        let terminal = fixture.talk();
        terminal.wait_for_text(LONG, "ready");

        if by_key {
            terminal.send(b"\x07f");
        } else {
            fixture.release("exit");
        }
        terminal.wait_for_text(LONG, "the gates run  gate 1 of 1: test");
        terminal.wait_for_text(LONG, "the conversation has ended");
        assert_eq!(fixture.state(), TaskState::Verifying);
        fixture.release("checked");
        terminal.wait_for_text(LONG, "✓ ready");
        assert_eq!(fixture.state(), TaskState::Passed);
    }
}

#[test]
fn an_agent_that_is_killed_with_a_changed_terminal_leaves_that_of_the_user_intact() {
    let script = "stty raw -echo\n\
                  printf '\\033[?1049h\\033[?1003h\\033[?1006h\\033[?2004h\\033[?1h\\033[?25l'\n\
                  printf '\\033[2J\\033[Hbroken'\n\
                  read -r line\nkill -KILL $$\n";
    let fixture = Fixture::new(script);
    let _stop = fixture.daemon();
    let settings = SettingsRecord::new(&fixture.home.path().join("settings"));
    let options = TerminalOptions::default().size(SIZE.0, SIZE.1);
    let mut terminal = Terminal::spawn(settings.wrap(&fixture.command(&[])), &options);
    begin(&terminal);
    terminal.wait_for_text(LONG, "broken");

    // In its raw mode, only this ends a line.
    terminal.send(b"\x0a");
    terminal.wait_for_text(LONG, "the conversation has ended");
    terminal.wait_for_text(LONG, "! stopped");
    terminal.send(b"\x03\x03");
    terminal.wait_for_exit(LONG);

    assert_eq!(settings.exit_code(), 0);
    assert_eq!(settings.after(), settings.before());
    assert_eq!(terminal.modes(), Modes::PLAIN);
    assert_eq!(fixture.state(), TaskState::Error);
}

/// What the mouse does at the cell (`x`, `y`) of the area of the agent.
fn mouse(button: u8, (x, y): (u16, u16), end: char) -> Vec<u8> {
    // The area begins in the cell (6, 6), and the terminal counts from 1.
    format!("\x1b[<{button};{};{}{end}", x + 7, y + 7).into_bytes()
}

/// How often `terminal` was told to write its clipboard.
fn clipboard_writes(terminal: &Terminal) -> usize {
    let output = terminal.output();
    let writes = output.windows(5).filter(|bytes| *bytes == b"\x1b]52;");
    writes.count()
}

fn printed(terminal: &Terminal, bytes: &str) -> bool {
    let output = terminal.output();
    output
        .windows(bytes.len())
        .any(|part| part == bytes.as_bytes())
}

#[test]
fn a_drag_over_the_agent_reaches_the_clipboard_of_the_terminal() {
    let script = format!("printf 'first row\\r\\nsecond 検索'\n{}", wait_for("end"));
    let fixture = Fixture::new(&script);
    let _stop = fixture.daemon();
    let terminal = fixture.talk();
    terminal.wait_for_text(LONG, "second 検索");

    terminal.send(&mouse(0, (6, 0), 'M'));
    terminal.send(&mouse(32, (7, 1), 'M'));
    terminal.send(&mouse(32, (8, 1), 'M'));
    assert_eq!(clipboard_writes(&terminal), 0);
    terminal.send(&mouse(0, (8, 1), 'm'));

    terminal.wait_for_text(LONG, "Sent 2 lines to the clipboard of your terminal.");
    // "row\nsecond 検" in Base64.
    let expected = "\x1b]52;c;cm93CnNlY29uZCDmpJw=\x1b\\";
    wait_until(LONG, || {
        printed(&terminal, expected)
            .then_some(())
            .ok_or("nothing was sent")
    });
    assert_eq!(clipboard_writes(&terminal), 1);
    fixture.release("end");
}

#[test]
fn an_agent_reaches_the_clipboard_after_the_mouse_unless_copying_is_turned_off() {
    for copies in [true, false] {
        let script = format!(
            "stty raw -echo\nprintf '\\033[?1000h\\033[?1006hready\\033]52;c;bm8=\\007'\n\
             head -c 18 > \"$records/typed\"\n\
             printf '\\033]52;c;eWVz\\007\\033]52;c;bm8=\\007done'\n{}",
            wait_for("end")
        );
        let fixture = Fixture::new(&script);
        if !copies {
            let settings = fixture.home.nook_dir().join("nook.toml");
            fs::write(settings, "[clipboard]\ncopy = false\n").expect("the file is written");
        }
        let _stop = fixture.daemon();
        let terminal = fixture.talk();
        terminal.wait_for_text(LONG, "ready");

        terminal.send(&mouse(0, (0, 0), 'M'));
        terminal.send(&mouse(0, (0, 0), 'm'));
        if copies {
            // It goes away on its own, so nothing else is waited for before it.
            terminal.wait_for_text(LONG, "Sent 1 line to the clipboard of your terminal.");
        }
        terminal.wait_for_text(LONG, "done");

        if copies {
            wait_until(LONG, || {
                printed(&terminal, "\x1b]52;c;eWVz\x1b\\")
                    .then_some(())
                    .ok_or("nothing was sent")
            });
        }
        assert_eq!(clipboard_writes(&terminal), usize::from(copies));
        fixture.release("end");
    }
}
