//! The files in which a fake agent reads what it is to do, and writes what it did.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::Path;
use std::process::{Command, Stdio, id};

use serde_json::Value;

use crate::fail;

pub(crate) fn read(path: impl AsRef<Path>) -> String {
    let path = path.as_ref();
    let read = fs::read(path).unwrap_or_else(|error| fail(format!("{}: {error}", path.display())));
    String::from_utf8_lossy(&read).into_owned()
}

pub(crate) fn decode(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or_else(|error| fail(format!("{error}: {json}")))
}

/// The file gets its name once it is whole, because a test may read it at any moment.
pub(crate) fn write(path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    let path = path.as_ref();
    let part = format!("{}.{}", path.display(), id());
    let written = fs::write(&part, text).and_then(|()| fs::rename(&part, path));
    written.unwrap_or_else(|error| fail(format!("{}: {error}", path.display())));
}

pub(crate) fn append(path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    let path = path.as_ref();
    let file = File::options().append(true).create(true).open(path);
    let added = file.and_then(|mut file| file.write_all(text.as_ref()));
    added.unwrap_or_else(|error| fail(format!("{}: {error}", path.display())));
}

/// The file as the input of a process.
pub(crate) fn open(path: impl AsRef<Path>) -> Stdio {
    let path = path.as_ref();
    let file = File::open(path);
    file.unwrap_or_else(|error| fail(format!("{}: {error}", path.display())))
        .into()
}

/// The code with which the shell command ended, or `None` if a signal ended it.
pub(crate) fn shell(command: &str) -> Option<i32> {
    let status = Command::new("/bin/sh").args(["-c", command]).status();
    code(status)
}

pub(crate) fn code(status: io::Result<std::process::ExitStatus>) -> Option<i32> {
    status
        .unwrap_or_else(|error| fail(format!("could not start: {error}")))
        .code()
}

/// What the user said in the record of a conversation, of which each line is JSON. `text` finds it in
/// a message.
pub(crate) fn said_in(record: &str, text: impl Fn(&Value) -> &Value) -> Value {
    let lines = record.split('\n').map(serde_json::from_str::<Value>);
    let lines = lines.filter_map(Result::ok);
    let said = lines.filter(|line| line["type"] == "user");
    said.map(|line| text(&line).clone()).collect()
}

/// Whether `matcher`, in which a hook names its tools, matches `tool`. If it does not say so itself, as
/// `^Bash$` does, a part of the name is enough unless it `is_whole`. For the real agents, it is a regular
/// expression. This knows only names with `|` between them, and fails for everything else.
pub(crate) fn matches(matcher: &str, tool: &str, is_whole: bool) -> bool {
    let whole = matcher
        .strip_prefix('^')
        .and_then(|it| it.strip_suffix('$'));
    let names = whole.unwrap_or(matcher);
    let is_name = |c: char| c.is_ascii_alphanumeric() || "_-|".contains(c);
    // In `^a|b$`, each sign is only for the name next to it.
    if !names.chars().all(is_name) || (whole.is_some() && names.contains('|')) {
        fail(format!("this fake cannot read the matcher {matcher:?}"));
    }
    let is_whole = is_whole || whole.is_some();
    { names.split('|') }.any(|name| tool == name || (!is_whole && tool.contains(name)))
}
