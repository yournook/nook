//! A process that does a few steps, and then stays until a signal stops it or its test is gone.

use std::env::{current_exe, set_current_dir, vars_os};
use std::fs::File;
use std::io::{BufRead as _, stdin};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, exit, id};
use std::thread::{sleep, spawn};
use std::time::Duration;

use rustix::process::{setpgid, setsid};
use signal_hook::consts::SIGTERM;
use signal_hook::iterator::Signals;

use crate::files::write;
use crate::wait::Test;
use crate::{fail, say};

/// `stay <test> [step ...]`, with these steps:
///
/// - `setsid`: leads a new session.
/// - `group`: leads a new process group.
/// - `fork`: ends, and a child does the rest.
/// - `child <step ...> end`: a child does these steps and stays too. Nobody reaps it.
/// - `ignore <signal>`: ignores the signal, as everything does that it starts from then on.
/// - `on-term <file>`: makes the file when it gets SIGTERM, and goes on.
/// - `end-on-term <file>`: makes the file when it gets SIGTERM, and ends.
/// - `in <directory>`: works there.
/// - `pid <file>`: writes its ID into the file, which is there once it is whole.
/// - `touch <file>`: makes the file.
/// - `say`: prints its ID in a line, if somebody can read it.
/// - `print <text>`: prints the text.
/// - `read`: reads a line.
/// - `wait <file>`: waits until the file is there.
/// - `while <file>`: ends once the file is gone, also after the last step.
/// - `name <text>`: does nothing, but whoever lists the processes sees it.
/// - `exit`: ends.
/// - `run <program> [argument ...]`: becomes this program.
pub(crate) fn run(args: &[String]) {
    let Some((id_of_test, steps)) = args.split_first() else {
        fail("stay needs the ID of the test");
    };
    let test = Test::of(id_of_test);
    // The programs of macOS hide their environment. So does this one there, or it would show the
    // variables of a task, by which Nook knows that a process is of that.
    let runs_another = steps.iter().any(|step| step == "run");
    if cfg!(target_os = "macos") && !runs_another && vars_os().next().is_some() {
        become_program(itself(id_of_test, steps).env_clear());
    }

    let mut lasts_with = None;
    let mut steps = steps.iter();
    while let Some(step) = steps.next() {
        let step = step.as_str();
        match step {
            "setsid" => drop(setsid().unwrap_or_else(|error| fail(error))),
            "group" => setpgid(None, None).unwrap_or_else(|error| fail(error)),
            "fork" => {
                start(id_of_test, steps.as_slice());
                exit(0);
            }
            "child" => drop(start(id_of_test, until_end(&mut steps))),
            "say" => {
                let _ =
                    rustix::io::write(rustix::stdio::stdout(), format!("{}\n", id()).as_bytes());
            }
            "read" => drop(stdin().lock().read_line(&mut String::new())),
            "exit" => exit(0),
            "run" => {
                let program = steps.next().unwrap_or_else(|| fail("run needs a program"));
                become_program(Command::new(program).args(steps.as_slice()));
            }
            _ => {
                let of = steps
                    .next()
                    .unwrap_or_else(|| fail(format!("cannot do {step:?}")));
                match step {
                    // Only a shell can do this without unsafe code. What it ignores, it hands on.
                    "ignore" => {
                        let ignores = format!("trap '' {of}; exec \"$0\" \"$@\"");
                        let itself = itself(id_of_test, steps.as_slice());
                        let mut shell = Command::new("/bin/sh");
                        shell.args(["-c", &ignores]).arg(itself.get_program());
                        become_program(shell.args(itself.get_args()));
                    }
                    "on-term" | "end-on-term" => on_term(of, step == "end-on-term"),
                    "in" => set_current_dir(of).unwrap_or_else(|error| fail(error)),
                    "pid" => write(of, id().to_string()),
                    "touch" => touch(of),
                    "print" => say(of),
                    "wait" => test.wait_until(|| Path::new(of).exists()),
                    "while" => lasts_with = Some(Path::new(of)),
                    "name" => {}
                    _ => fail(format!("cannot do {step:?}")),
                }
            }
        }
    }
    while test.is_there() && lasts_with.is_none_or(Path::exists) {
        sleep(Duration::from_secs(1));
    }
}

/// The steps of a `child`, which can have a `child` of its own.
fn until_end<'a>(steps: &mut std::slice::Iter<'a, String>) -> &'a [String] {
    let rest = steps.as_slice();
    let mut open = 1;
    for (at, step) in steps.enumerate() {
        match step.as_str() {
            "child" => open += 1,
            "end" => open -= 1,
            _ => {}
        }
        if open == 0 {
            return &rest[..at];
        }
    }
    fail("the steps of a child have no end")
}

fn itself(test: &str, steps: &[String]) -> Command {
    let mut itself = Command::new(current_exe().unwrap_or_else(|error| fail(error)));
    itself.args(["stay", test]).args(steps);
    itself
}

fn start(test: &str, steps: &[String]) -> Child {
    let child = itself(test, steps).spawn();
    child.unwrap_or_else(|error| fail(error))
}

fn become_program(command: &mut Command) -> ! {
    let error = command.exec();
    fail(format!("{}: {error}", command.get_program().display()))
}

fn on_term(file: &str, ends: bool) {
    let mut signals = Signals::new([SIGTERM]).unwrap_or_else(|error| fail(error));
    let file = file.to_owned();
    spawn(move || {
        for _ in signals.forever() {
            touch(&file);
            if ends {
                exit(0);
            }
        }
    });
}

fn touch(file: &str) {
    File::create(file).unwrap_or_else(|error| fail(format!("{file}: {error}")));
}
