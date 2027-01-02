//! The files in which a fake agent reads what it is to do, and writes what it did.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::Path;
use std::process::{Command, Stdio, id};
use std::time::{SystemTime, UNIX_EPOCH};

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

/// What the agent uses, as the real one writes it, with `{now}` for the time. Nothing if the test
/// does not say it.
pub(crate) fn used(dir: &str) -> String {
    let used = fs::read_to_string(format!("{dir}/uses.jsonl")).unwrap_or_default();
    used.replace("{now}", &now())
}

/// In UTC, to the millisecond.
pub(crate) fn now() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_else(|error| fail(error));
    let (days, rest) = (now.as_secs() / 86_400, now.as_secs() % 86_400);
    let length = |year: u64| if year.is_multiple_of(4) { 366 } else { 365 };
    let (mut year, mut day) = (1970, days);
    while day >= length(year) {
        (year, day) = (year + 1, day - length(year));
    }
    let february = length(year) - 337;
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if day < length {
            break;
        }
        (month, day) = (month + 1, day - length);
    }
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    let (day, millis) = (day + 1, now.subsec_millis());
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

pub(crate) fn open(path: impl AsRef<Path>) -> Stdio {
    let path = path.as_ref();
    let file = File::open(path);
    file.unwrap_or_else(|error| fail(format!("{}: {error}", path.display())))
        .into()
}

/// This is `None` if a signal ended the command.
pub(crate) fn shell(command: &str) -> Option<i32> {
    let status = Command::new("/bin/sh").args(["-c", command]).status();
    code(status)
}

pub(crate) fn code(status: io::Result<std::process::ExitStatus>) -> Option<i32> {
    status
        .unwrap_or_else(|error| fail(format!("could not start: {error}")))
        .code()
}

/// Each line of `record` is JSON. `text` finds what was said in a message.
pub(crate) fn said_in(record: &str, text: impl Fn(&Value) -> &Value) -> Value {
    let lines = record.split('\n').map(serde_json::from_str::<Value>);
    let lines = lines.filter_map(Result::ok);
    let said = lines.filter(|line| line["type"] == "user");
    said.map(|line| text(&line).clone()).collect()
}

/// If `matcher` does not say so itself, as `^Bash$` does, a part of the name is enough unless it
/// `is_whole`. For the real agents, it is a regular expression. This knows only names with `|`
/// between them, and fails for everything else.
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
