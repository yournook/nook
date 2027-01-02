//! What a fake agent does one after the other, and what a hook tells it meanwhile.

use std::fs::read_to_string;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::files::{append, decode, read};

/// How often an agent goes on after it was told something.
const MORE: u32 = 3;

/// Those of `calls.json`. With a file `works-until-told`, the last one comes again and again until a
/// hook has told the agent something in this run, and then [`MORE`] times.
pub(crate) struct Calls {
    dir: PathBuf,
    all: Vec<Value>,
    at: usize,
    /// What was told in earlier runs.
    told_before: usize,
    more: u32,
}

impl Calls {
    pub(crate) fn of(dir: &str) -> Self {
        let calls = decode(&read(format!("{dir}/calls.json")));
        let dir = PathBuf::from(dir);
        Self {
            told_before: told(&dir),
            dir,
            all: calls.as_array().cloned().unwrap_or_default(),
            at: 0,
            more: MORE,
        }
    }
}

impl Iterator for Calls {
    type Item = Value;

    fn next(&mut self) -> Option<Value> {
        self.at += 1;
        if let Some(call) = self.all.get(self.at - 1) {
            return Some(call.clone());
        }
        if !self.dir.join("works-until-told").exists() {
            return None;
        }
        if told(&self.dir) > self.told_before {
            self.more = self.more.checked_sub(1)?;
        }
        self.all.last().cloned()
    }
}

fn told(dir: &Path) -> usize {
    { read_to_string(dir.join("told")) }.map_or(0, |told| told.lines().count())
}

/// Notes the `additionalContext` of what a hook for `event` printed, as the model gets it.
pub(crate) fn note_told(dir: &str, event: &str, printed: &str) {
    let printed: Map<String, Value> = serde_json::from_str(printed).unwrap_or_default();
    let Some(output) = printed.get("hookSpecificOutput") else {
        return;
    };
    if let Some(news) = output["additionalContext"].as_str()
        && output["hookEventName"] == event
    {
        append(format!("{dir}/told"), format!("{news}\n"));
    }
}
