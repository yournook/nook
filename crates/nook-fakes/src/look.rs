//! Writes down what a process can see of how it was started, for the tests of `launch` in `nook-core`.

use std::env::{current_dir, vars};
use std::fs::{metadata, read_dir};
use std::io::{IsTerminal as _, stderr, stdin, stdout};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::process::exit;

use rustix::process::{getpgrp, getpid};
use rustix::termios::{tcgetpgrp, tcgetwinsize, ttyname};

use crate::fail;
use crate::files::append;

/// `look <file> [argument ...]`. Its ID is in the file only in comparison with the group that it leads.
pub(crate) fn run(args: &[String]) {
    let Some((file, args)) = args.split_first() else {
        fail("look needs a file");
    };
    let args: Vec<String> = args.iter().map(|arg| format!("<{arg}>")).collect();
    let mut lines = vec![format!("args {}", args.join(" "))];
    let mut variables: Vec<_> = vars().collect();
    variables.sort();
    lines.extend(
        variables
            .iter()
            .map(|(name, value)| format!("{name}={value}")),
    );
    lines.push(format!(
        "in {}",
        current_dir().unwrap_or_default().display()
    ));
    lines.push(format!("leads {}", u8::from(getpgrp() == getpid())));
    lines.extend(files());
    let streams = [
        (
            stdin().is_terminal(),
            ttyname(stdin(), vec![]).is_ok(),
            tcgetpgrp(stdin()),
        ),
        (
            stdout().is_terminal(),
            ttyname(stdout(), vec![]).is_ok(),
            tcgetpgrp(stdout()),
        ),
        (
            stderr().is_terminal(),
            ttyname(stderr(), vec![]).is_ok(),
            tcgetpgrp(stderr()),
        ),
    ];
    for (fd, (is_terminal, has_name, group)) in streams.into_iter().enumerate() {
        let leads = is_terminal && group == Ok(getpid());
        lines.push(format!(
            "terminal {fd} {} {}",
            u8::from(has_name),
            u8::from(leads)
        ));
    }
    if stdin().is_terminal() {
        let size = tcgetwinsize(stdin()).unwrap_or_else(|error| fail(error));
        lines.push(format!("size {} {}", size.ws_row, size.ws_col));
        let mut typed = String::new();
        let _ = stdin().read_line(&mut typed);
        lines.push(format!("typed {}", typed.trim_end_matches('\n')));
    }
    append(file, lines.join("\n") + "\n");
    exit(7);
}

/// The files that it has got. The number of the pipe that tells what a step left depends on the files
/// of the daemon, and so does its place among those that the tests themselves got from who started them.
fn files() -> Vec<String> {
    let mut files = Vec::new();
    let entries = read_dir("/dev/fd").unwrap_or_else(|error| fail(error));
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // The one for this list is gone by now, or is a directory.
        let Ok(file) = metadata(entry.path()) else {
            continue;
        };
        if file.is_dir() {
            continue;
        }
        // Each terminal has another device.
        let is_terminal = file.file_type().is_char_device() && {
            let opened = std::fs::File::open(entry.path());
            opened.is_ok_and(|it| it.is_terminal())
        };
        let device = if is_terminal {
            "terminal".to_owned()
        } else {
            file.rdev().to_string()
        };
        let name = if name.len() > 1 { "pipe" } else { &name };
        files.push(format!("file {name} mode {} device {device}", file.mode()));
    }
    files.sort();
    files
}
