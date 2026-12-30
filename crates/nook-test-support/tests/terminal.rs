use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use nook_test_support::{
    Modes, SettingsRecord, TempHome, Terminal, TerminalOptions, child_processes, fakes,
    live_processes_in_group, run_until_stopped, wait_until,
};

const LONG: Duration = Duration::from_secs(30);

fn sh(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

#[test]
fn the_program_sees_a_terminal_of_the_size_and_the_environment_asked_for() {
    let mut terminal = Terminal::spawn(
        sh(
            "stty size; echo \"term=$TERM no_color=${NO_COLOR-unset} colorterm=${COLORTERM-unset}\"",
        ),
        &TerminalOptions::default().size(10, 70),
    );

    assert!(terminal.wait_for_exit(LONG).success());
    assert_eq!(
        terminal.screen_text(),
        "10 70\nterm=xterm-256color no_color=unset colorterm=unset"
    );
}

#[test]
fn variables_of_the_options_are_set_after_the_color_variables_are_removed() {
    let mut terminal = Terminal::spawn(
        sh("echo \"no_color=${NO_COLOR-unset}\""),
        &TerminalOptions::default().env("NO_COLOR", "1"),
    );

    terminal.wait_for_exit(LONG);
    assert_eq!(terminal.screen_text(), "no_color=1");
}

#[test]
fn the_terminal_answers_the_questions_of_the_program() {
    // The raw mode keeps the answers from being echoed, and the program
    // reads exactly as many bytes as the two answers have.
    let script = "stty raw -echo; \
        printf '\\033]11;?\\033\\\\\\033[c'; \
        reply=$(dd bs=1 count=34 2>/dev/null); \
        stty sane; printf 'reply=%s\\n' \"$reply\" | tr -d '\\033'";
    let terminal = Terminal::spawn(
        sh(script),
        &TerminalOptions::default().background(Some([0x10, 0x20, 0x30])),
    );

    terminal.wait_for_text(LONG, "reply=");
    assert_eq!(
        terminal.screen_text(),
        "reply=]11;rgb:1010/2020/3030\\[?62;22c"
    );
}

#[test]
fn the_foreground_that_the_terminal_tells_is_the_opposite_of_its_background() {
    let script = "stty raw -echo; \
        printf '\\033]10;?\\033\\\\'; \
        reply=$(dd bs=1 count=25 2>/dev/null); \
        stty sane; printf 'reply=%s\\n' \"$reply\" | tr -d '\\033'";
    let terminal = Terminal::spawn(
        sh(script),
        &TerminalOptions::default().background(Some([0x10, 0x20, 0x30])),
    );

    terminal.wait_for_text(LONG, "reply=");
    assert_eq!(terminal.screen_text(), "reply=]10;rgb:efef/dfdf/cfcf\\");
}

#[test]
fn a_terminal_without_a_background_answers_only_the_device_attributes() {
    let script = "stty raw -echo; \
        printf '\\033]11;?\\033\\\\\\033[c'; \
        reply=$(dd bs=1 count=9 2>/dev/null); \
        stty sane; printf 'reply=%s\\n' \"$reply\" | tr -d '\\033'";
    let terminal = Terminal::spawn(sh(script), &TerminalOptions::default().background(None));

    terminal.wait_for_text(LONG, "reply=");
    assert_eq!(terminal.screen_text(), "reply=[?62;22c");
}

#[test]
fn only_a_terminal_with_exact_keys_says_so_and_keeps_what_the_program_sets() {
    let script = "stty raw -echo min 0 time 5; printf '\\033[?u\\033[>1u'; \
        reply=$(dd bs=64 count=1 2>/dev/null | tr -d '\\033'); stty sane; \
        printf 'reply=%s.' \"$reply\"; read -r line; printf '\\033[<1uoff'; read -r line";
    for (exact_keys, reply) in [(true, "reply=[?0u."), (false, "reply=.")] {
        let options = TerminalOptions::default().exact_keys(exact_keys);
        let terminal = Terminal::spawn(sh(script), &options);

        terminal.wait_for_text(LONG, reply);
        assert_eq!(terminal.modes().exact_keys, exact_keys);
        terminal.send(b"\r");
        terminal.wait_for_text(LONG, "off");
        assert_eq!(terminal.modes(), Modes::PLAIN);
    }
}

#[test]
fn the_modes_follow_what_the_program_sets_and_resets() {
    let script = "printf '\\033[?1049h\\033[?1002h\\033[?1006h\\033[?2004h\\033[?25lon'; \
        read -r line; \
        printf '\\033[?25h\\033[?2004l\\033[?1006l\\033[?1002l\\033[?1049loff'; \
        read -r line";
    let terminal = Terminal::spawn(sh(script), &TerminalOptions::default());
    terminal.wait_for_text(LONG, "on");
    assert_eq!(
        terminal.modes(),
        Modes {
            alternate_screen: true,
            mouse: true,
            bracketed_paste: true,
            cursor_hidden: true,
            exact_keys: false,
        }
    );
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "off");
    assert_eq!(terminal.modes(), Modes::PLAIN);
}

#[test]
fn what_is_sent_reaches_the_program_as_keys() {
    let terminal = Terminal::spawn(
        sh("read -r line; echo \"got $line\""),
        &TerminalOptions::default(),
    );

    terminal.send(b"abc\r");

    terminal.wait_for_text(LONG, "got abc");
}

#[test]
fn the_exit_status_is_the_one_of_the_program() {
    let mut terminal = Terminal::spawn(sh("exit 7"), &TerminalOptions::default());

    assert_eq!(terminal.wait_for_exit(LONG).code(), Some(7));
}

/// Prints `last words` right before its end, after two lines were typed. The file
/// tells that they are printed.
fn last_words(printed: &Path) -> Command {
    let mut command = Command::new(fakes());
    command.args(["stay", &std::process::id().to_string()]);
    command.args(["print", "ready", "read", "read", "print", "last words"]);
    command.arg("touch").arg(printed).arg("exit");
    command
}

/// Runs `then` while the readers of `terminals` cannot go on, because each needs the
/// screen for what it has read.
fn while_nobody_reads(terminals: &[Terminal], then: &dyn Fn()) {
    match terminals.split_first() {
        Some((first, rest)) => first.with_screen(|_| while_nobody_reads(rest, then)),
        None => then(),
    }
}

#[test]
fn the_last_output_of_a_program_is_kept_however_late_it_is_read() {
    let home = TempHome::new();
    let printed = |number: usize| home.path().join(number.to_string());
    let mut terminals: Vec<Terminal> = (0..20)
        .map(|number| Terminal::spawn(last_words(&printed(number)), &TerminalOptions::default()))
        .collect();
    for terminal in &terminals {
        terminal.wait_for_text(LONG, "ready");
    }

    while_nobody_reads(&terminals, &|| {
        for terminal in &terminals {
            // The terminal echoes the key. Once the reader has that, it waits for the
            // screen.
            terminal.send(b"\r");
            wait_until(LONG, || {
                let output = terminal.output();
                if output == b"ready" {
                    Err(output)
                } else {
                    Ok(())
                }
            });
            terminal.send(b"\r");
        }
        for number in 0..terminals.len() {
            wait_until(LONG, || printed(number).exists().then_some(()).ok_or(()));
        }
        // macOS throws the output of a program away if nobody reads it for a while
        // after the end. This program is on a terminal that nobody reads, so it is
        // gone when that has happened to it.
        let (_pty, pts) = pty_process::blocking::open().expect("a terminal should open");
        let mut unread = pty_process::blocking::Command::new("echo")
            .arg("unread")
            .spawn(pts)
            .expect("echo should start");
        wait_until(LONG, || {
            let status = unread.try_wait().expect("echo can be waited for");
            status.ok_or("echo has not ended")
        });
    });

    for terminal in &mut terminals {
        assert!(terminal.wait_for_exit(LONG).success());
        let screen = terminal.screen_text();
        assert!(screen.ends_with("last words"), "{screen:?}");
    }
}

#[test]
fn a_test_that_panics_on_the_screen_does_not_wait_forever_for_the_program() {
    let home = TempHome::new();
    let printed = home.path().join("printed");
    let terminal = Terminal::spawn(last_words(&printed), &TerminalOptions::default());
    terminal.wait_for_text(LONG, "ready");

    let panicked = catch_unwind(AssertUnwindSafe(|| {
        terminal.with_screen(|_| -> () { panic!("on purpose") });
    }));
    assert!(panicked.is_err());
    terminal.send(b"\r\r");
    wait_until(LONG, || printed.exists().then_some(()).ok_or(()));

    let (dropped, is_dropped) = mpsc::channel();
    thread::spawn(move || {
        drop(terminal);
        dropped.send(()).expect("the test waits");
    });
    is_dropped
        .recv_timeout(LONG)
        .expect("the program should end");
}

#[test]
fn the_program_is_killed_when_the_terminal_is_dropped() {
    let terminal = Terminal::spawn(sh(&run_until_stopped()), &TerminalOptions::default());
    // The program is the leader of its session and of its group.
    let group = terminal.pid();
    assert!(live_processes_in_group(group).contains(&group));

    drop(terminal);

    wait_until(LONG, || {
        let alive = live_processes_in_group(group);
        if alive.is_empty() { Ok(()) } else { Err(alive) }
    });
}

fn record(script: &str) -> (SettingsRecord, i32, TempHome) {
    let home = TempHome::new();
    let record = SettingsRecord::new(home.path());
    let mut command = sh(script);
    command.env("GREETING", "hello").current_dir("/");
    let mut terminal = Terminal::spawn(record.wrap(&command), &TerminalOptions::default());
    assert!(terminal.wait_for_exit(LONG).success());
    let code = record.exit_code();
    (record, code, home)
}

#[test]
fn a_program_that_puts_the_settings_back_leaves_them_as_they_were() {
    let (record, code, _home) = record("echo \"$GREETING from $(pwd)\"; exit 5");

    assert_eq!(code, 5);
    assert_eq!(record.before(), record.after());
}

#[test]
fn a_program_that_leaves_the_terminal_raw_shows_in_the_settings() {
    let (record, _, _home) = record("stty raw -echo");

    assert_ne!(record.before(), record.after());
}

#[test]
fn the_wrapper_runs_the_program_in_the_directory_and_with_the_variables_of_the_command() {
    let home = TempHome::new();
    let record = SettingsRecord::new(home.path());
    let mut command = sh("echo \"$GREETING from $(pwd)\"");
    command.env("GREETING", "hello").current_dir("/");
    let mut terminal = Terminal::spawn(record.wrap(&command), &TerminalOptions::default());

    terminal.wait_for_exit(LONG);

    assert_eq!(terminal.screen_text(), "hello from /");
}

#[test]
fn the_children_of_a_process_are_found() {
    let script = format!("{}; echo done", run_until_stopped());
    let terminal = Terminal::spawn(sh(&script), &TerminalOptions::default());

    let children = wait_until(LONG, || {
        let children = child_processes(terminal.pid());
        if children.is_empty() {
            Err(())
        } else {
            Ok(children)
        }
    });

    assert_eq!(children.len(), 1);
}
