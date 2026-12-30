//! Stands in for Claude Code in the tests of `nook lead` and in scripts/e2e.sh. `claude` stands in for
//! the one that does tasks and runs hooks.
//!
//! It says whether its conversation is new. For each line that a person types, it does what follows
//! `run ` in a shell, and answers. With a prompt, it is the agent of a task, and changes a file.
//!
//! It knows nothing of rules that ask, so its commands run at once, as after a yes of the person.

use std::io::{BufRead as _, stdin};
use std::process::Command;

use crate::files::{code, write};
use crate::say;

pub(crate) fn run(args: &[String]) {
    let mut args = args.iter();
    let mut goes_on = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" => break,
            "--settings" | "--append-system-prompt" | "--session-id" => {
                args.next();
            }
            "--resume" => goes_on = args.next().is_some(),
            _ => {}
        }
    }
    if args.next().is_some() {
        write("work", "done\n");
        return;
    }
    say(if goes_on { "goes on\n" } else { "is new\n" });
    for line in stdin().lock().split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        if let Some(command) = line.strip_prefix("run ") {
            code(Command::new("sh").args(["-c", command]).status());
        }
        say(format!("answer to <{line}>\n"));
    }
}
