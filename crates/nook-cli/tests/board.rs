//! Tests of the board that `nook` opens, on a pseudo-terminal, against a real
//! daemon and fake agents.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{LONG, StopDaemon, open_gate};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::queue::Priority;
use nook_core::store::EventStore;
use nook_core::task::TaskState;
use nook_test_support::{
    FakeAgent, Modes, SettingsRecord, Step, TempHome, Terminal, TerminalOptions, TestRepo,
    child_processes, stderr_of, stdout_of, wait_until,
};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::Value;

/// The registered project `app`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    /// The script of the agent of every project.
    agent: PathBuf,
}

/// A repository `dir` in the home, registered as `project`, whose agent is the
/// script `agent` and whose gate passes.
fn registered_repo(home: &TempHome, dir: &str, project: &str, agent: &Path) -> TestRepo {
    let repo = committed_repo(home, dir, agent);
    home.register_project(project, repo.path());
    repo
}

/// A repository `dir` in the home that nook does not know, with the `nook.toml` that
/// registered ones have, committed.
fn committed_repo(home: &TempHome, dir: &str, agent: &Path) -> TestRepo {
    let repo = TestRepo::init(home.path().join(dir));
    repo.set_user();
    repo.write_nook_toml(&format!(
        "max_parallel = 2\n\
         [[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
        agent.display()
    ));
    repo.commit("initial commit");
    repo
}

impl Fixture {
    fn new(agent: &FakeAgent) -> Self {
        Self::in_home(TempHome::new(), agent)
    }

    fn in_home(home: TempHome, agent: &FakeAgent) -> Self {
        let agent = agent.write_to(home.path()).path().to_owned();
        let repo = registered_repo(&home, "repo", "app", &agent);
        Self { home, repo, agent }
    }

    /// Registers another project, `name`, with the same agent.
    fn add_project(&self, name: &str) -> TestRepo {
        registered_repo(&self.home, name, name, &self.agent)
    }

    fn command(&self, args: &[&str]) -> Command {
        self.command_in(self.repo.path(), args)
    }

    fn command_in(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(dir);
        command
    }

    /// Runs `nook` with `args` and returns what it printed.
    fn nook(&self, args: &[&str]) -> String {
        self.nook_in(self.repo.path(), args)
    }

    /// Runs `nook` with `args` in the repository `dir`.
    fn nook_in(&self, dir: &Path, args: &[&str]) -> String {
        let output = self
            .command_in(dir, args)
            .output()
            .expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    }

    /// The board on a terminal of the size.
    fn board(&self, options: &TerminalOptions) -> Terminal {
        Terminal::spawn(self.command(&[]), options)
    }

    /// Has the mark of what runs stand still.
    fn turn_the_motion_off(&self) {
        let settings = self.home.nook_dir().join("ui.toml");
        std::fs::write(settings, "[screen]\nmotion = false\n").expect("the file is written");
    }

    /// Starts the daemon, so that a board does not.
    fn daemon(&self) -> StopDaemon<'_> {
        self.nook(&["daemon", "start"]);
        StopDaemon(&self.home)
    }

    fn status(&self) -> Vec<Value> {
        let json = self.nook(&["status", "--json"]);
        let mut output: Value = serde_json::from_str(&json).expect("the output is JSON");
        match output["tasks"].take() {
            Value::Array(tasks) => tasks,
            other => panic!("{other}"),
        }
    }

    fn wait_for_state(&self, id: u64, state: &str) {
        wait_until(LONG, || {
            let tasks = self.status();
            match tasks.iter().find(|task| task["id"] == id) {
                Some(task) if task["state"] == state => Ok(()),
                _ => Err(tasks),
            }
        });
    }

    /// Records a task in `state` as the daemon would have. Call it while the
    /// daemon runs: one that starts ends the active tasks.
    fn record(&self, state: TaskState, reason: &str) {
        let nook = NookDir::new(self.home.nook_dir());
        let project: ProjectName = "app".parse().expect("the name is valid");
        let mut store = EventStore::create(&nook, &project).expect("the store should open");
        store
            .create_task(|id| {
                let branch = format!("nook/{id}");
                nook_core::event::TaskCreated {
                    worktree: nook.worktrees(&project).join(branch.replace('/', "-")),
                    branch,
                    state,
                    reason: reason.to_owned(),
                    prompt: None,
                    agent: None,
                    scope: Vec::new(),
                    interactive: false,
                    issue: None,
                    title: None,
                    by_label: false,
                    after: Vec::new(),
                    blocked_by: Vec::new(),
                    priority: Priority::Normal,
                    from_file: None,
                    reach: None,
                    by_lead: None,
                }
            })
            .expect("the task should be created");
    }
}

fn size(rows: u16, cols: u16) -> TerminalOptions {
    TerminalOptions::default().size(rows, cols)
}

/// Waits until a board with a task is drawn to its end. The
/// screen arrives from top to bottom, so only its last line says that all of it
/// is there. In a narrow one, the last keys have no room beside those of a task that failed.
fn wait_for_tasks(terminal: &Terminal) {
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let last = text.trim_end().lines().next_back()?;
        let is_whole = last.contains("n new") || last.contains("c recheck");
        (last.contains("enter open") && is_whole).then_some(())
    });
}

/// Presses `q` twice.
fn leave(terminal: &Terminal) {
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "Press q again to leave nook. The tasks keep running.");
    terminal.send(b"q");
}

fn signal(pid: u32, signal: Signal) {
    let pid = Pid::from_raw(pid.cast_signed()).expect("the pid is valid");
    kill_process(pid, signal).expect("the signal should be sent");
}

/// The pid of the `nook` that the shell of a [`SettingsRecord`] runs.
fn nook_under(shell: &Terminal) -> u32 {
    wait_until(LONG, || match child_processes(shell.pid()).as_slice() {
        [only] => Ok(*only),
        other => Err(other.to_vec()),
    })
}

#[test]
fn the_board_shows_the_tasks_with_the_states_and_the_reasons_of_status_json() {
    let fixture = Fixture::new(&FakeAgent::new());
    fixture.turn_the_motion_off();
    let _stop = fixture.daemon();
    for (state, reason) in [
        (TaskState::Queued, "waiting for a slot"),
        (TaskState::Preparing, "a slot was free"),
        (TaskState::Running, "the agent started"),
        (TaskState::Verifying, "the agent ended"),
        (TaskState::Passed, "all checks passed"),
        (TaskState::NeedsReview, "the task changed nothing"),
        (TaskState::Failed, "test: exit code 101"),
        (TaskState::Error, "agent: exit code 1"),
        (TaskState::Cleaned, "the worktree was removed"),
    ] {
        fixture.record(state, reason);
    }
    let tasks = fixture.status();
    assert_eq!(tasks.len(), 9, "{tasks:?}");

    let terminal = fixture.board(&size(40, 200));

    wait_for_tasks(&terminal);
    let screen = terminal.screen_text();
    for task in &tasks {
        let id = task["id"].as_u64().expect("the ID is a number");
        let state = task["state"].as_str().expect("the state is text");
        let reason = task["reason"].as_str().expect("the reason is text");
        let mark = match state {
            "queued" => "·",
            "preparing" | "running" | "verifying" => "▸",
            "needs_review" => "?",
            "failed" => "✗",
            "error" => "!",
            "passed" => "✓",
            // A cleaned task is counted, not shown.
            "cleaned" => {
                assert!(!screen.contains(&format!("{id} ")), "{screen}");
                continue;
            }
            other => panic!("{other}"),
        };
        assert!(
            screen.contains(&format!("{mark} {id} ")),
            "task {id} is not on the board:\n{screen}"
        );
        // The card of a task that works says what the task does, which the
        // reason of the store does not.
        if matches!(
            state,
            "queued" | "needs_review" | "passed" | "failed" | "error"
        ) {
            assert!(
                screen.contains(reason),
                "{reason:?} is not on the board:\n{screen}"
            );
        }
    }
    leave(&terminal);
}

#[test]
fn the_mark_of_a_running_task_turns_unless_the_motion_is_off() {
    for turns in [true, false] {
        let fixture = Fixture::new(&FakeAgent::new());
        if !turns {
            fixture.turn_the_motion_off();
        }
        let _stop = fixture.daemon();
        fixture.record(TaskState::Running, "the agent started");
        // Without room for the list of projects, whose count has a `▸` too.
        let terminal = fixture.board(&size(30, 100));
        wait_for_tasks(&terminal);

        // Each mark is there for 100 ms, so these are seen while nothing else happens.
        let marks: &[&str] = if turns {
            &["⠹", "⠴", "⠏"]
        } else {
            &["▸"]
        };
        for mark in marks {
            terminal.wait_for_text(LONG, &format!("{mark} 1 "));
        }
        let output = String::from_utf8_lossy(&terminal.output()).into_owned();
        assert_eq!(output.contains('⠹'), turns);
        assert_eq!(output.contains('▸'), !turns);
        leave(&terminal);
    }
}

/// How much CPU the process has taken, in seconds, from `ps`. On macOS it counts in
/// steps of 10 ms.
fn cpu_seconds(pid: u32) -> f64 {
    let output = Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()
        .expect("ps should run");
    let time = stdout_of(&output);
    let parts = time.trim().split(':');
    parts.fold(0.0, |sum, part| {
        sum * 60.0 + part.parse::<f64>().expect("a part of the time is a number")
    })
}

/// Prints the CPU time, the frames, and the bytes of open boards with three working
/// tasks, with the motion and without it. All boards are open at the same time, so that
/// both ways see the same load. Run it with
///
/// ```text
/// cargo test --release -p nook-cli cpu_of_an_open_board -- --ignored --nocapture
/// ```
#[test]
#[ignore = "it measures and checks nothing"]
fn cpu_of_an_open_board() {
    const FOR: std::time::Duration = std::time::Duration::from_secs(40);
    let measure = |turns: bool| {
        let fixture = Fixture::new(&FakeAgent::new());
        if !turns {
            fixture.turn_the_motion_off();
        }
        let _stop = fixture.daemon();
        for state in [
            TaskState::Preparing,
            TaskState::Running,
            TaskState::Verifying,
        ] {
            fixture.record(state, "it works");
        }
        let terminal = fixture.board(&size(34, 120));
        wait_for_tasks(&terminal);
        std::thread::sleep(std::time::Duration::from_secs(3));
        let (cpu, bytes) = (cpu_seconds(terminal.pid()), terminal.output().len());
        std::thread::sleep(FOR);
        let used = cpu_seconds(terminal.pid()) - cpu;
        let output = terminal.output();
        let sent = String::from_utf8_lossy(&output[bytes..]).into_owned();
        let frames = sent.matches("\x1b[?2026h").count();
        println!(
            "motion {turns}: {:.3}% CPU, {frames} frames, {} bytes in {FOR:?}",
            used / FOR.as_secs_f64() * 100.0,
            sent.len()
        );
        leave(&terminal);
    };
    std::thread::scope(|scope| {
        for round in 0..10 {
            scope.spawn(move || measure(round % 2 == 0));
        }
    });
}

#[test]
fn q_twice_and_a_signal_give_the_terminal_back_as_it_was() {
    for way_out in ["q q", "SIGTERM", "SIGHUP"] {
        let fixture = Fixture::new(&FakeAgent::new());
        let _stop = fixture.daemon();
        let record = SettingsRecord::new(&fixture.home.path().join("settings"));
        let mut terminal = Terminal::spawn(
            record.wrap(&fixture.command(&[])),
            &TerminalOptions::default(),
        );
        terminal.wait_for_text(LONG, "No open tasks.");
        assert!(terminal.modes().alternate_screen, "{way_out}");
        assert!(terminal.modes().mouse, "{way_out}");
        assert!(terminal.modes().bracketed_paste, "{way_out}");

        match way_out {
            "q q" => leave(&terminal),
            "SIGTERM" => signal(nook_under(&terminal), Signal::TERM),
            _ => signal(nook_under(&terminal), Signal::HUP),
        }
        terminal.wait_for_exit(LONG);

        assert_eq!(record.exit_code(), 0, "{way_out}");
        assert_eq!(record.before(), record.after(), "{way_out}: stty -g");
        assert_eq!(terminal.modes(), Modes::PLAIN, "{way_out}");
    }
}

#[test]
fn a_task_goes_on_after_the_board_is_left_and_ends_passed() {
    let home = TempHome::new();
    let gate = home.path().join("gate");
    let fixture = Fixture::in_home(
        home,
        &FakeAgent::new()
            .step(Step::WaitForFile(gate.clone()))
            .write("change.txt", "changed\n"),
    );
    let _stop = fixture.daemon();
    fixture.nook(&["run", "wait at the gate"]);
    let mut terminal = fixture.board(&size(30, 120));
    terminal.wait_for_text(LONG, "the agent works");

    leave(&terminal);
    terminal.wait_for_exit(LONG);

    let tasks = fixture.status();
    assert_eq!(tasks[0]["state"], "running", "{tasks:?}");
    open_gate(&gate);
    fixture.wait_for_state(1, "passed");
}

#[test]
fn a_project_that_is_not_shown_is_followed_and_its_tasks_do_not_reach_the_board() {
    let fixture = Fixture::new(&FakeAgent::new().write("change.txt", "changed\n"));
    let _stop = fixture.daemon();
    let other = fixture.add_project("other");
    fixture.nook(&["run", "the task of app"]);
    fixture.wait_for_state(1, "passed");
    // The list beside the board takes 22 columns, so the cards need more than 120.
    let mut terminal = fixture.board(&size(30, 140));
    terminal.wait_for_text(LONG, "the task of app");

    // Task 1 of `other` has the same number as the task of `app`, and ends while
    // the board is open.
    fixture.nook_in(other.path(), &["run", "the task of other"]);
    wait_until(LONG, || {
        let json = fixture.nook_in(other.path(), &["status", "--json"]);
        let status: Value = serde_json::from_str(&json).expect("the output is JSON");
        match status["tasks"][0]["state"].as_str() {
            Some("passed") => Ok(()),
            state => Err(state.map(str::to_owned)),
        }
    });
    // The board is still alive, and still follows `app`.
    fixture.nook(&["run", "the second task of app"]);
    terminal.wait_for_text(LONG, "the second task of app");

    let screen = terminal.screen_text();
    assert!(screen.contains("the task of app"), "{screen}");
    assert!(!screen.contains("the task of other"), "{screen}");
    leave(&terminal);
    assert!(terminal.wait_for_exit(LONG).success());
}

#[test]
fn the_list_follows_every_project_while_one_board_is_shown_and_marks_the_one_that_needs_you() {
    // The task of `app` ends passed, and that of `other` waits for the user,
    // because its agent changes nothing.
    let fixture = Fixture::new(&FakeAgent::new().write("change.txt", "changed\n"));
    let _stop = fixture.daemon();
    let quiet = FakeAgent::new().write_to(&fixture.home.path().join("quiet"));
    let other = registered_repo(&fixture.home, "other", "other", quiet.path());
    fixture.nook(&["run", "the task of app"]);
    fixture.wait_for_state(1, "passed");
    // 140 columns have room for the list beside the board.
    let terminal = fixture.board(&size(30, 140));
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let (list, board) = (text.contains("1 app"), text.contains("the task of app"));
        let others = text.contains("2 other") && text.contains("no open tasks");
        (list && board && others && text.contains("✓1")).then_some(())
    });

    // A task of the project that is not shown needs the user: the list says it
    // and marks the project, and the board stays that of `app`.
    fixture.nook_in(other.path(), &["run", "the task of other"]);
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.contains("●2 other") && text.contains("?1")).then_some(())
    });
    // The list of `app` follows its own events while that board is shown.
    fixture.nook(&["run", "the second task of app"]);
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.contains("the second task of app") && text.contains("✓2")).then_some(())
    });
    let screen = terminal.screen_text();
    assert!(screen.contains("●2 other"), "{screen}");
    assert!(!screen.contains("the task of other"), "{screen}");

    // `2` in the list shows its board and takes the mark away.
    terminal.send(b"\x102\r");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let board = text.contains("the task of other") && text.contains("nook other");
        (board && !text.contains("●2 other")).then_some(())
    });
    let screen = terminal.screen_text();
    assert!(!screen.contains("the second task of app"), "{screen}");
    assert!(screen.contains("✓2"), "the list still counts app: {screen}");
    leave(&terminal);
}

#[test]
fn open_details_show_the_gates_and_the_changes_as_soon_as_there_are_any() {
    let fixture = Fixture::new(&FakeAgent::new().write("change.txt", "changed\n"));
    let _stop = fixture.daemon();
    fixture.nook(&["run", "change a file"]);
    let terminal = fixture.board(&size(30, 120));

    terminal.wait_for_text(LONG, "change a file");
    // They can be open while the task runs, so the results are read again.
    terminal.send(b"\r");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.contains("✓ test") && text.contains("change.txt")).then_some(())
    });
    terminal.esc_until_gone(LONG, "change.txt");
    leave(&terminal);
}

#[test]
fn the_board_says_that_the_daemon_is_lost_and_shows_the_tasks_after_it_returns() {
    let fixture = Fixture::new(&FakeAgent::new().write("change.txt", "changed\n"));
    let _stop = fixture.daemon();
    fixture.nook(&["run", "the first"]);
    fixture.wait_for_state(1, "passed");
    let terminal = fixture.board(&size(30, 120));
    terminal.wait_for_text(LONG, "✓ 1 ");

    fixture.nook(&["daemon", "stop"]);
    terminal.wait_for_text(LONG, "Connection lost");

    // The next command starts a daemon, and with it a task.
    fixture.nook(&["run", "the second"]);
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (!text.contains("Connection lost") && text.contains("✓ 1 ") && text.contains("2 "))
            .then_some(())
    });
    fixture.wait_for_state(2, "passed");
    terminal.wait_for_text(LONG, "✓ 2 ");
    leave(&terminal);
}

#[test]
fn another_key_takes_the_question_back_and_q_twice_leaves() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    let mut terminal = fixture.board(&size(24, 80));
    terminal.wait_for_text(LONG, "No open tasks");

    terminal.send(b"q");
    terminal.wait_for_text(LONG, "Press q again to leave nook.");
    terminal.send(b"j");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("Press q again")).then_some(())
    });
    // Still open: the question starts again.
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "Press q again to leave nook.");
    terminal.send(b"j");

    terminal.send(b"\x1b");
    terminal.wait_for_text(LONG, "Press q twice to leave nook.");
    terminal.send(b":q\r");
    terminal.wait_for_exit(LONG);
}

#[test]
fn typed_text_of_another_language_finds_a_task_and_the_cursor_follows_it() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    fixture.record(TaskState::Failed, "ｶﾞｰﾄﾞの検査");
    fixture.record(TaskState::Failed, "test: exit code 101");
    let mut terminal = fixture.board(&size(24, 80));
    wait_for_tasks(&terminal);
    terminal.wait_for_text(LONG, "▌✗ 2");

    terminal.send("/ガード".as_bytes());
    // After the margin, the slash, and three wide characters.
    terminal.wait_for(LONG, |screen| {
        (screen.cursor_position() == (23, 8) && !screen.hide_cursor()).then_some(())
    });
    terminal.send(b"\x1b[D");
    terminal.wait_for(LONG, |screen| {
        (screen.cursor_position() == (23, 6)).then_some(())
    });
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "▌✗ 1");
    terminal.send("：ｑ\r".as_bytes());
    terminal.wait_for_exit(LONG);
}

#[test]
fn the_colors_follow_the_background_of_the_terminal_and_the_environment() {
    // The mark of a task that failed and the mark of one that passed.
    let colors = |options: TerminalOptions| {
        let fixture = Fixture::new(&FakeAgent::new());
        let _stop = fixture.daemon();
        fixture.record(TaskState::Failed, "test: exit code 101");
        fixture.record(TaskState::Passed, "all checks passed");
        let terminal = fixture.board(&options);
        wait_for_tasks(&terminal);
        let found = terminal.with_screen(|screen| {
            let (rows, cols) = screen.size();
            let (rows, cols) = (rows.get(), cols.get());
            let mut found = Vec::new();
            for row in 0..rows {
                for col in 0..cols {
                    let Some(cell) = screen.cell(row, col) else {
                        continue;
                    };
                    if ["✗", "✓"].contains(&cell.contents()) {
                        found.push((cell.contents().to_owned(), cell.fgcolor()));
                    }
                }
            }
            found
        });
        let asked = String::from_utf8_lossy(&terminal.output()).contains("\x1b]11;?");
        let any_color = terminal.with_screen(|screen| {
            let (rows, cols) = screen.size();
            let (rows, cols) = (rows.get(), cols.get());
            (0..rows)
                .flat_map(|row| (0..cols).map(move |col| (row, col)))
                .filter_map(|(row, col)| screen.cell(row, col))
                .any(|cell| [cell.fgcolor(), cell.bgcolor()] != [vt100::Color::Default; 2])
        });
        leave(&terminal);
        (found, asked, any_color)
    };
    let indexed = |index| vt100::Color::Idx(index);

    let (dark, asked, _) = colors(size(30, 100).background(Some([0, 0, 0])));
    assert!(asked);
    assert!(dark.contains(&("✗".to_owned(), indexed(211))), "{dark:?}");
    assert!(dark.contains(&("✓".to_owned(), indexed(151))), "{dark:?}");

    let (light, _, _) = colors(size(30, 100).background(Some([255, 255, 255])));
    assert!(light.contains(&("✗".to_owned(), indexed(125))), "{light:?}");
    assert!(light.contains(&("✓".to_owned(), indexed(28))), "{light:?}");

    let (silent, asked, _) = colors(size(30, 100).background(None));
    assert!(asked);
    assert!(
        silent.contains(&("✗".to_owned(), indexed(211))),
        "dark without an answer: {silent:?}"
    );

    let (exact, _, _) = colors(size(30, 100).background(None).env("COLORTERM", "truecolor"));
    let red = vt100::Color::Rgb(0xf3, 0x8b, 0xa8);
    assert!(exact.contains(&("✗".to_owned(), red)), "{exact:?}");

    let (plain, asked, any_color) = colors(
        size(30, 100)
            .background(Some([255, 255, 255]))
            .env("NO_COLOR", "1"),
    );
    assert!(!asked, "the terminal is not asked");
    assert!(!any_color, "no color at all: {plain:?}");
    assert!(plain.iter().any(|(mark, _)| mark == "✗"), "{plain:?}");
    assert!(plain.iter().any(|(mark, _)| mark == "✓"), "{plain:?}");

    let (dumb, asked, any_color) = colors(size(30, 100).env("TERM", "dumb"));
    assert!(!asked, "the terminal is not asked");
    assert!(!any_color, "no color at all: {dumb:?}");
}

#[test]
fn an_answer_about_the_colors_that_comes_too_late_is_not_typed() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    let terminal = fixture.board(&size(40, 132).background(None));
    terminal.wait_for_text(LONG, "No open tasks");
    let answers = b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\\x1b]11;rgb:0000/0000/0000\x1b\\";

    // The key comes in the same read as the answers, or right after them.
    for round in 0..50 {
        if round % 2 == 0 {
            terminal.send(&[answers.as_slice(), b"n"].concat());
        } else {
            terminal.send(answers);
            terminal.send(b"n");
        }
        terminal.wait_for_text(LONG, "What should the agent do?");
        terminal.esc_until_gone(LONG, "What should the agent do?");
    }
}

#[test]
fn a_key_that_begins_as_an_answer_does_not_wait_for_another_one() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    let terminal = fixture.board(&size(40, 132));
    terminal.wait_for_text(LONG, "No open tasks");
    let hint = "Press q twice to leave nook.";
    terminal.send(b"\x1b");
    terminal.wait_for_text(LONG, hint);

    // `alt+]`. Every key takes the hint away.
    terminal.send(b"\x1b]");

    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains(hint)).then_some(())
    });
}

/// The screen with the list of the keys, which is closed again.
fn keys_of_space(terminal: &Terminal) -> String {
    terminal.send(b" ");
    terminal.wait_for_text(LONG, "what you can do here");
    terminal.wait_for_text(LONG, "press a key");
    let shown = terminal.screen_text();
    terminal.esc_until_gone(LONG, "what you can do here");
    shown
}

#[test]
fn a_terminal_that_reports_ctrl_with_a_digit_goes_to_the_project_with_that_number() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    fixture.add_project("other");
    let terminal = fixture.board(&size(30, 140).exact_keys(true));
    wait_for_board_of(&terminal, "app");
    let keys = keys_of_space(&terminal);
    assert!(keys.contains("ctrl+1-9"), "{keys}");

    terminal.send(b"\x1b[50;5u");
    wait_for_board_of(&terminal, "other");
    // `ctrl+3`, which is no `esc` here.
    terminal.send(b"\x1b[51;5u");
    terminal.wait_for_text(LONG, "Nothing has the number 3.");
    terminal.send(b"\x1b[112;5u");
    terminal.wait_for_text(LONG, "enter board   i lead");
    terminal.send(b"1");
    wait_for_board_of(&terminal, "app");
    leave_and_wait(terminal);
}

#[test]
fn a_terminal_that_does_not_report_ctrl_with_a_digit_keeps_esc_and_goes_with_ctrl_p() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    fixture.add_project("other");
    let terminal = fixture.board(&size(30, 140));
    wait_for_board_of(&terminal, "app");
    let keys = keys_of_space(&terminal);
    assert!(keys.contains("ctrl+p"), "{keys}");
    assert!(!keys.contains("ctrl+1-9"), "{keys}");

    // What such a terminal sends for `ctrl+3`, and for `ctrl+1`.
    terminal.send(b"\x1b");
    terminal.wait_for_text(LONG, "Press q twice to leave nook.");
    terminal.send(b"1");
    terminal.wait_for_text(LONG, "There is no task 1 on this board.");
    wait_for_board_of(&terminal, "app");

    terminal.send(b"\x10");
    terminal.wait_for_text(LONG, "enter board   i lead");
    terminal.send(b"2");
    wait_for_board_of(&terminal, "other");
    leave_and_wait(terminal);
}

#[test]
fn a_terminal_that_does_not_report_ctrl_with_a_digit_goes_nowhere_with_the_keys_that_look_like_it()
{
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    // Each of the numbers 4 to 7 is there.
    for project in ["b", "c", "d", "e", "f", "g"] {
        fixture.add_project(project);
    }
    let terminal = fixture.board(&size(40, 140));
    wait_for_board_of(&terminal, "app");
    // `ctrl+\`, `ctrl+]`, `ctrl+^`, and `ctrl+/`, on the board and in the list. The digit after
    // them says which board is there then.
    for (byte, on_the_board, in_the_list) in [
        (0x1c, b'4', b'0'),
        (0x1d, b'5', b'1'),
        (0x1e, b'6', b'2'),
        (0x1f, b'7', b'3'),
    ] {
        for (keys, digit) in [
            (vec![byte, on_the_board], on_the_board),
            (vec![0x10, byte, b'\r', in_the_list], in_the_list),
        ] {
            terminal.send(&keys);
            let said = format!("There is no task {} on this board.", char::from(digit));
            terminal.wait_for_text(LONG, &said);
            wait_for_board_of(&terminal, "app");
        }
    }
    leave_and_wait(terminal);
}

/// A repository that no project is registered for.
fn unregistered() -> (TempHome, TestRepo) {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    repo.write("README.md", "an app\n");
    repo.commit("initial commit");
    (home, repo)
}

/// Opens the board in `dir`.
fn board_in(home: &TempHome, dir: &Path) -> Terminal {
    let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
    command.current_dir(dir);
    Terminal::spawn(command, &size(30, 140))
}

/// Waits until the first row says that the board of `project` is shown.
fn wait_for_board_of(terminal: &Terminal, project: &str) {
    let head = format!("nook {project}");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let is_shown = text.lines().next()?.contains(&head);
        (is_shown && text.contains("No open tasks.")).then_some(())
    });
}

fn leave_and_wait(mut terminal: Terminal) {
    leave(&terminal);
    assert!(terminal.wait_for_exit(LONG).success());
}

/// The projects `app` and `other`, of which the board of `other` was open last.
fn other_was_open_last() -> (Fixture, TestRepo) {
    let fixture = Fixture::new(&FakeAgent::new());
    let other = fixture.add_project("other");
    let terminal = fixture.board(&size(30, 140));
    wait_for_board_of(&terminal, "app");
    terminal.send(b"\x102\r");
    wait_for_board_of(&terminal, "other");
    leave_and_wait(terminal);
    (fixture, other)
}

fn registry_of(home: &TempHome) -> Option<String> {
    std::fs::read_to_string(home.nook_dir().join("projects.toml")).ok()
}

#[test]
fn in_a_project_and_in_its_worktree_the_board_of_that_project_is_first() {
    let (fixture, _other) = other_was_open_last();
    let _stop = StopDaemon(&fixture.home);
    let worktree = fixture.home.path().join("worktree");
    let path = worktree.to_str().expect("the path is UTF-8");
    fixture.repo.git(&["worktree", "add", "-b", "topic", path]);

    for dir in [fixture.repo.path(), &worktree] {
        let terminal = board_in(&fixture.home, dir);
        wait_for_board_of(&terminal, "app");
        leave_and_wait(terminal);
    }
}

#[test]
fn outside_of_a_repository_the_last_open_board_is_first_and_after_its_removal_the_first_one() {
    let (fixture, _other) = other_was_open_last();
    let _stop = StopDaemon(&fixture.home);
    let outside = fixture.home.path();

    let terminal = board_in(&fixture.home, outside);
    wait_for_board_of(&terminal, "other");
    let screen = terminal.screen_text();
    assert!(!screen.contains("is not in nook"), "{screen}");
    leave_and_wait(terminal);

    fixture.nook(&["project", "remove", "other"]);
    let terminal = board_in(&fixture.home, outside);
    wait_for_board_of(&terminal, "app");
    leave_and_wait(terminal);
}

#[test]
fn after_a_group_is_gone_the_project_of_the_card_that_was_chosen_there_is_first() {
    let fixture = Fixture::new(&FakeAgent::new().write("change.txt", "changed\n"));
    let _stop = fixture.daemon();
    let other = fixture.add_project("other");
    fixture.nook(&["run", "the task of app", "--wait"]);
    fixture.nook_in(other.path(), &["run", "the task of other", "--wait"]);
    fixture.nook(&["group", "add", "shop", "app", "other"]);
    let terminal = fixture.board(&size(30, 140));
    terminal.wait_for_text(LONG, "the task of app");
    terminal.send(b"\x101\r");
    terminal.wait_for_text(LONG, "shop group of 2");
    terminal.wait_for_text(LONG, "the task of other");
    // The search chooses the card of the second project.
    let choose_other_and_leave = |terminal: Terminal| {
        terminal.send(b"/of other\r");
        terminal.wait_for_text(LONG, "┏━ ✓ 1 · other");
        leave_and_wait(terminal);
    };
    choose_other_and_leave(terminal);

    // The next one does not forget it before a card is chosen.
    let terminal = board_in(&fixture.home, fixture.home.path());
    terminal.wait_for_text(LONG, "shop group of 2");
    terminal.wait_for_text(LONG, "the task of other");
    let last = NookDir::new(fixture.home.nook_dir()).last_project();
    let last = std::fs::read_to_string(last).expect("it was saved");
    assert!(last.starts_with("other\ngroup "), "{last}");
    choose_other_and_leave(terminal);

    fixture.nook(&["group", "remove", "shop"]);
    let terminal = board_in(&fixture.home, fixture.home.path());
    terminal.wait_for_text(LONG, "nook other");
    leave_and_wait(terminal);
}

#[test]
fn in_a_directory_that_was_deleted_the_board_opens() {
    let (fixture, _other) = other_was_open_last();
    let _stop = StopDaemon(&fixture.home);
    let gone = fixture.home.path().join("gone");
    std::fs::create_dir(&gone).expect("the directory should be created");
    let mut command = fixture.home.command("/bin/sh");
    command
        .args(["-c", "rmdir \"$1\" && exec \"$2\"", "sh"])
        .arg(&gone)
        .arg(env!("CARGO_BIN_EXE_nook"))
        .current_dir(&gone);

    let terminal = Terminal::spawn(command, &size(30, 140));

    wait_for_board_of(&terminal, "other");
    assert!(!gone.exists());
    leave_and_wait(terminal);
}

#[test]
fn in_a_repository_that_git_cannot_read_the_board_opens() {
    let (fixture, _other) = other_was_open_last();
    let _stop = StopDaemon(&fixture.home);
    let broken = fixture.home.path().join("broken");
    std::fs::create_dir(&broken).expect("the directory should be created");
    std::fs::write(broken.join(".git"), "gitdir: /nowhere\n").expect("the file should be written");

    let terminal = board_in(&fixture.home, &broken);

    wait_for_board_of(&terminal, "other");
    leave_and_wait(terminal);
}

#[test]
fn the_board_opens_while_the_folder_of_the_last_project_is_missing() {
    let (fixture, other) = other_was_open_last();
    let _stop = StopDaemon(&fixture.home);
    std::fs::rename(other.path(), fixture.home.path().join("moved"))
        .expect("the folder should be moved");

    let terminal = board_in(&fixture.home, fixture.home.path());

    terminal.wait_for(LONG, |screen| {
        screen
            .contents()
            .lines()
            .next()?
            .contains("nook other")
            .then_some(())
    });
    terminal.send(b"\x101\r");
    wait_for_board_of(&terminal, "app");
    leave_and_wait(terminal);
}

#[test]
fn an_unregistered_repository_shows_the_last_board_and_a_message_and_stays_as_it_is() {
    let (fixture, _other) = other_was_open_last();
    let _stop = StopDaemon(&fixture.home);
    let shop = committed_repo(&fixture.home, "code/shop", &fixture.agent);
    let before = registry_of(&fixture.home);

    let terminal = board_in(&fixture.home, shop.path());
    wait_for_board_of(&terminal, "other");
    terminal.wait_for_text(LONG, "shop is not in nook. ctrl+p and then n adds it.");
    leave_and_wait(terminal);

    assert_eq!(registry_of(&fixture.home), before);
    assert_eq!(shop.git(&["status", "--porcelain", "--ignored"]), "");
}

#[test]
fn without_a_project_the_empty_board_opens_in_every_directory_and_registers_nothing() {
    let (home, repo) = unregistered();
    let _stop = StopDaemon(&home);

    let terminal = board_in(&home, home.path());
    wait_for_no_project(&terminal);
    leave_and_wait(terminal);

    let terminal = board_in(&home, repo.path());
    wait_for_no_project(&terminal);
    terminal.wait_for_text(LONG, "repo is not in nook. n adds it.");
    leave_and_wait(terminal);

    assert_eq!(registry_of(&home), None);
    assert!(!repo.path().join("nook.toml").exists());
}

#[test]
fn the_unregistered_repository_is_offered_first_and_enter_adds_it() {
    let (home, repo) = unregistered();
    let _stop = StopDaemon(&home);
    // It comes before the other one by its path.
    let _earlier = TestRepo::init(home.path().join("a-repo"));
    let terminal = board_in(&home, repo.path());
    terminal.wait_for_text(LONG, "repo is not in nook. n adds it.");

    terminal.send(b"n");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let first = text.lines().position(|line| line.contains("/repo"))?;
        let second = text.lines().position(|line| line.contains("/a-repo"))?;
        (first < second).then_some(())
    });
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Nook recognized no known kind");
    assert_eq!(registry_of(&home), None, "nothing is confirmed yet");
    assert!(!repo.path().join("nook.toml").exists());
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "Added repo.");
    assert!(repo.path().join("nook.toml").exists());
    terminal.esc_until_gone(LONG, "Commit nook.toml");
    wait_for_board_of(&terminal, "repo");
    leave_and_wait(terminal);
}

/// Opens the board on a terminal that does not answer, prints the pid of the
/// board, and ends without a drop, so the terminal is gone but not the board.
#[test]
#[ignore = "runs only as the process that `a_board_ends_if_its_terminal_is_closed_while_it_starts` starts"]
fn closed_terminal_fixture() {
    let board = Terminal::spawn(
        Command::new(env!("CARGO_BIN_EXE_nook")),
        &TerminalOptions {
            attributes: false,
            ..TerminalOptions::default()
        },
    );
    wait_until(LONG, || {
        let output = String::from_utf8_lossy(&board.output()).into_owned();
        if output.contains("\x1b[?u") {
            Ok(())
        } else {
            Err(output)
        }
    });
    println!("\nboard {}", board.pid());
    std::process::exit(0);
}

#[test]
fn a_board_ends_if_its_terminal_is_closed_while_it_starts() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = fixture.daemon();
    let output = fixture
        .home
        .command(std::env::current_exe().expect("the test binary has a path"))
        .args([
            "board::closed_terminal_fixture",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .current_dir(fixture.repo.path())
        .output()
        .expect("the fixture should run");
    let stdout = stdout_of(&output);
    let board = stdout
        .lines()
        .find_map(|line| Pid::from_raw(line.strip_prefix("board ")?.parse().ok()?))
        .unwrap_or_else(|| panic!("no pid of a board: {stdout}{}", stderr_of(&output)));

    let ended = std::panic::catch_unwind(|| {
        wait_until(LONG, || match test_kill_process(board) {
            Ok(()) => Err("the board still runs"),
            Err(_) => Ok(()),
        });
    });
    if let Err(failure) = ended {
        let _ = kill_process(board, Signal::KILL);
        std::panic::resume_unwind(failure);
    }
}

/// Waits until the board says that the list of projects has no project.
fn wait_for_no_project(terminal: &Terminal) {
    terminal.wait_for_text(LONG, "No projects yet. n adds one.");
}

/// Writes `text` into the field of a dialog, one key after the other.
fn type_text(terminal: &Terminal, text: &str) {
    for char in text.chars() {
        terminal.send(char.to_string().as_bytes());
    }
}

/// The agent of a project that waits at `gate`, so that its tasks stay active.
fn waiting_agent(home: &TempHome) -> (FakeAgent, PathBuf) {
    let gate = home.path().join("gate");
    let agent = FakeAgent::new()
        .step(Step::WaitForFile(gate.clone()))
        .write("change.txt", "changed\n");
    (agent, gate)
}

#[test]
fn a_repository_is_added_renamed_removed_and_added_again_by_keys_and_its_tasks_are_back() {
    let fixture = Fixture::new(&FakeAgent::new().write("change.txt", "changed\n"));
    let _stop = fixture.daemon();
    let shop = committed_repo(&fixture.home, "code/shop", &fixture.agent);
    // The list beside the board takes 22 columns more than the cards need.
    let mut terminal = fixture.board(&size(40, 140));
    terminal.wait_for_text(LONG, "No open tasks.");

    // Add it: the list has the keys, `n` opens the dialog, and the text narrows it.
    terminal.send(b"\x10");
    terminal.send(b"n");
    terminal.wait_for_text(LONG, "Add a project");
    terminal.wait_for_text(LONG, "~/code/shop");
    type_text(&terminal, "shop");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Added shop.");
    fixture.nook_in(shop.path(), &["run", "the task of shop"]);
    wait_until(LONG, || {
        let json = fixture.nook_in(shop.path(), &["status", "--json"]);
        let status: Value = serde_json::from_str(&json).expect("the output is JSON");
        match status["tasks"][0]["state"].as_str() {
            Some("passed") => Ok(()),
            state => Err(state.map(str::to_owned)),
        }
    });
    // The board that is shown follows the project that was just added.
    terminal.wait_for_text(LONG, "the task of shop");

    // Rename it.
    terminal.send(b"\x10");
    terminal.send(b"e");
    terminal.wait_for_text(LONG, "Project shop");
    terminal.send(b"\x7f\x7f\x7f\x7f");
    type_text(&terminal, "store");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "The project is now called store.");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.contains("store") && !text.contains("Project shop")).then_some(())
    });

    // Remove it. Nothing of the repository is deleted.
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Remove store from nook");
    terminal.send(b"\r");
    terminal.wait_for_text(
        LONG,
        "Removed store from nook. Its repository is as it was.",
    );
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("the task of shop")).then_some(())
    });
    assert!(shop.path().join("nook.toml").exists());
    assert!(shop.path().join(".git").exists());

    // Add it again: its tasks are back.
    terminal.send(b"n");
    terminal.wait_for_text(LONG, "Add a project");
    terminal.wait_for_text(LONG, "~/code/shop");
    type_text(&terminal, "shop");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "again. Its tasks are back.");
    terminal.wait_for_text(LONG, "the task of shop");

    leave(&terminal);
    assert!(terminal.wait_for_exit(LONG).success());
}

#[test]
fn a_project_with_a_running_task_is_not_removed_and_the_dialog_says_why_until_the_task_ends() {
    let home = TempHome::new();
    let (agent, gate) = waiting_agent(&home);
    let fixture = Fixture::in_home(home, &agent);
    let _stop = fixture.daemon();
    fixture.nook(&["run", "wait at the gate"]);
    let mut terminal = fixture.board(&size(40, 140));
    terminal.wait_for_text(LONG, "the agent works");

    terminal.send(b"\x10");
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Remove app from nook");
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "task 1 is running");
    let screen = terminal.screen_text();
    assert!(screen.contains("Remove app from nook"), "{screen}");
    assert!(!screen.contains("No projects yet."), "{screen}");
    assert_eq!(fixture.status().len(), 1, "the project stays");

    open_gate(&gate);
    fixture.wait_for_state(1, "passed");
    // The same dialog tries again, now that every task has ended.
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Removed app from nook. Its repository is as it was.");
    wait_for_no_project(&terminal);
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "Press q again to leave nook.");
    terminal.send(b"q");
    assert!(terminal.wait_for_exit(LONG).success());
}

#[test]
fn a_task_waits_for_the_one_that_was_chosen_and_cannot_be_changed_once_it_has_started() {
    let home = TempHome::new();
    let (agent, gate) = waiting_agent(&home);
    let fixture = Fixture::in_home(home, &agent);
    let _stop = fixture.daemon();
    fixture.nook(&["run", "first"]);
    let mut terminal = fixture.board(&size(40, 140));
    terminal.wait_for_text(LONG, "the agent works");

    terminal.send(b"n");
    terminal.wait_for_text(LONG, "What should the agent do?");
    type_text(&terminal, "second");
    terminal.send(b"\t\t\t\t\t\t ");
    terminal.wait_for_text(LONG, "The new task starts after");
    terminal.send(b" ");
    terminal.wait_for_text(LONG, "1 chosen");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "task 1  first");
    terminal.send(b"\r");
    fixture.wait_for_state(2, "waiting");
    let second = &fixture.status()[1];
    assert_eq!(second["held_back_by"][0]["task"], 1, "{second}");

    // The new task is chosen, so its keys are shown.
    terminal.wait_for_text(LONG, "C change");
    terminal.send(b"C");
    terminal.wait_for_text(LONG, "Change when task 2 starts");
    terminal.send(b"\x1b[C");
    open_gate(&gate);
    wait_until(LONG, || {
        let tasks = fixture.status();
        match tasks[1]["state"].as_str() {
            Some("waiting" | "queued") | None => Err(tasks),
            Some(_) => Ok(()),
        }
    });
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "only a waiting or queued task can be changed");
    let screen = terminal.screen_text();
    assert!(screen.contains("Change when task 2 starts"), "{screen}");
    assert!(screen.contains("task 1  first"), "{screen}");
    assert_eq!(fixture.status()[1]["priority"], "normal");

    terminal.esc_until_gone(LONG, "Change when task 2 starts");
    leave(&terminal);
    assert!(terminal.wait_for_exit(LONG).success());
}

#[test]
fn a_project_with_a_queued_task_is_not_removed_and_the_dialog_says_which() {
    let home = TempHome::new();
    let (agent, gate) = waiting_agent(&home);
    let fixture = Fixture::in_home(home, &agent);
    let _stop = fixture.daemon();
    // Two tasks fill the slots of the project, so that the third one waits.
    for prompt in ["first", "second", "third"] {
        fixture.nook(&["run", prompt]);
    }
    // The third one can be queued while the first one still prepares.
    fixture.wait_for_state(1, "running");
    fixture.wait_for_state(3, "queued");
    let mut terminal = fixture.board(&size(40, 140));
    terminal.wait_for_text(LONG, "third");

    terminal.send(b"\x10");
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Remove app from nook");
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "task 3 is queued");
    let screen = terminal.screen_text();
    assert!(screen.contains("task 1 is running"), "{screen}");
    assert!(screen.contains("Remove app from nook"), "{screen}");
    assert_eq!(fixture.status().len(), 3, "the project stays");

    open_gate(&gate);
    terminal.esc_until_gone(LONG, "Remove app from nook");
    assert_eq!(fixture.status().len(), 3, "the project stays");
    leave(&terminal);
    assert!(terminal.wait_for_exit(LONG).success());
}
