//! See section 2.11 of `docs/agent-behavior.md`.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::mem::take;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;
use serde::Deserialize;

use crate::file::Reading;
use crate::tokens::Used;
use crate::{RunRecords, Tokens};

/// Below the directory with this name, the records are in one for each year, month, and day.
const RECORDS: &str = "sessions";
const DEPTH: usize = 3;

/// An answer to the agent or to a subagent.
const ANSWER: &str = "token_usage_record";
const EVENT: &str = "event_msg";
/// Of an event: an answer to the model that reviews operations for the agent. Codex writes it into
/// the record of the agent.
const OF_REVIEW: &str = "raw_response_completed";
/// Of an event: a request is over, also if its answer broke off or told no usage.
const END: &str = "token_count";
/// Of an event: somebody stopped the agent, which ends by itself then.
const ABORTED: &str = "turn_aborted";
/// A summary takes the place of the conversation.
const COMPACTED: &str = "compacted";

#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Timestamp,
    payload: OfEvent,
}

#[derive(Debug, Deserialize)]
struct OfEvent {
    /// Only an event has it, and an item of the conversation.
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Recorded {
    payload: Answer,
}

#[derive(Debug, Deserialize)]
struct Answer {
    response_id: Option<String>,
    #[serde(alias = "token_usage")]
    usage: Usage,
}

/// Codex says 0 for a detail that the server did not tell.
#[expect(clippy::struct_field_names, reason = "the lines have these names")]
#[derive(Debug, Deserialize)]
struct Usage {
    /// With both numbers about the cache.
    input_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
    #[serde(default)]
    cache_write_input_tokens: u64,
    output_tokens: u64,
    #[serde(default)]
    reasoning_output_tokens: u64,
}

impl From<Usage> for Used {
    fn from(usage: Usage) -> Self {
        let (cache_read, cache_written) =
            (usage.cached_input_tokens, usage.cache_write_input_tokens);
        let of_cache = cache_read.saturating_add(cache_written);
        Self {
            input: usage.input_tokens.saturating_sub(of_cache),
            cache_read,
            cache_written,
            output: usage.output_tokens,
            reasoning: usage.reasoning_output_tokens,
            cost: 0.0,
        }
    }
}

#[derive(Debug, Deserialize)]
struct First {
    payload: Meta,
}

#[derive(Debug, Deserialize)]
struct Meta {
    /// Of the agent, also in the record of a subagent.
    session_id: String,
}

/// Which requests of one record have ended without an answer that is in it.
#[derive(Debug, Default)]
struct Requests {
    has_answer: bool,
    unanswered: u32,
    /// Whether the last end was one of them, and whether the last answer came after such an end.
    is_last_unanswered: bool,
    follows_unanswered: bool,
}

impl Requests {
    fn answer(&mut self) {
        self.has_answer = true;
        self.follows_unanswered = self.is_last_unanswered;
    }

    fn end(&mut self) {
        self.is_last_unanswered = !take(&mut self.has_answer);
        self.unanswered += u32::from(self.is_last_unanswered);
    }

    /// If Codex itself asks for the summary, and not the server, it writes an end before that answer
    /// and one behind it. In both cases, another one comes after this.
    fn compact(&mut self) {
        let is_extra = take(&mut self.follows_unanswered) && !self.has_answer;
        self.unanswered -= u32::from(is_extra);
        self.has_answer = true;
    }
}

#[derive(Debug)]
struct Read {
    reading: Reading,
    used: Used,
    has_answers: bool,
    /// The IDs of the answers. One can be in several records.
    known: HashSet<String>,
}

pub(super) fn tokens(run: &RunRecords<'_>) -> io::Result<Tokens> {
    let mut read = Read {
        reading: Reading::within(run.limit),
        used: Used::default(),
        has_answers: false,
        known: HashSet::new(),
    };
    // Those of the agent itself come first, because there can be more others than the limit allows.
    let mut records: HashSet<PathBuf> = HashSet::new();
    for conversation in run.conversations {
        match conversation.transcript {
            Some(transcript) if records.insert(transcript.to_owned()) => {
                read.record(transcript, run.since)?;
            }
            Some(_) => {}
            None => read.reading.lack(),
        }
    }
    for conversation in run.conversations {
        let Some(transcript) = conversation.transcript else {
            continue;
        };
        for record in changed_next_to(transcript, run.since, &read.reading) {
            if records.contains(&record) {
                continue;
            }
            // Most of them are of other agents, so one that cannot be read takes nothing away.
            let Ok(Some(first)) = read.reading.first_line::<First>(&record) else {
                read.reading.lack();
                continue;
            };
            if first.payload.session_id == conversation.session {
                if read.record(&record, run.since).is_err() {
                    read.reading.lack();
                }
                records.insert(record);
            }
        }
    }
    if !read.has_answers {
        // Versions that do not write such lines are still in use.
        return Ok(Tokens::UNKNOWN);
    }
    let tokens = read.used.tokens(run.is_whole && read.reading.has_all());
    Ok(tokens.without_untold_cache())
}

impl Read {
    fn record(&mut self, path: &Path, since: SystemTime) -> io::Result<()> {
        let Self {
            reading,
            used,
            has_answers,
            known,
        } = self;
        let mut requests = Requests::default();
        reading.each_line(path, |line| {
            let Ok(Line {
                kind,
                timestamp,
                payload,
            }) = serde_json::from_slice(line)
            else {
                return reading.lack();
            };
            if SystemTime::from(timestamp) < since {
                return;
            }
            match (kind.as_str(), payload.kind.as_deref()) {
                (ANSWER, _) => requests.answer(),
                (EVENT, Some(OF_REVIEW)) => {}
                (EVENT, Some(END)) => return requests.end(),
                (EVENT, Some(ABORTED)) => return reading.lack(),
                (COMPACTED, _) => return requests.compact(),
                _ => return,
            }
            let Ok(Recorded { payload }) = serde_json::from_slice(line) else {
                return reading.lack();
            };
            if payload.response_id.is_none_or(|id| known.insert(id)) {
                *used += payload.usage.into();
                *has_answers = true;
            }
        })?;
        if requests.unanswered > 0 {
            reading.lack();
        }
        Ok(())
    }
}

/// The records of all conversations that changed since then. Those of subagents are among them, in
/// the directory of the day on which each began.
fn changed_next_to(transcript: &Path, since: SystemTime, reading: &Reading) -> Vec<PathBuf> {
    let records = { transcript.ancestors().nth(DEPTH + 1) }
        .filter(|dir| dir.file_name() == Some(OsStr::new(RECORDS)));
    let Some(records) = records else {
        reading.lack();
        return Vec::new();
    };
    let entries = |dir: &PathBuf| entries(dir, reading);
    let mut dirs = vec![records.to_owned()];
    for _ in 0..DEPTH {
        let below = dirs.iter().flat_map(entries);
        let below = below.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
        dirs = below.map(|entry| entry.path()).collect();
    }
    let files = dirs.iter().flat_map(entries);
    let changed = files.filter(|entry| {
        let changed = { entry.metadata().ok() }.filter(fs::Metadata::is_file);
        changed.is_some_and(|it| it.modified().is_ok_and(|at| at >= since))
    });
    let records = changed.map(|entry| entry.path());
    records
        .filter(|path| path.extension() == Some(OsStr::new("jsonl")))
        .collect()
}

/// What cannot be read is lacking.
fn entries<'a>(dir: &Path, reading: &'a Reading) -> impl Iterator<Item = fs::DirEntry> + use<'a> {
    let entries = fs::read_dir(dir).inspect_err(|_| reading.lack());
    { entries.into_iter().flatten() }
        .take_while(|_| reading.goes_on())
        .filter_map(|entry| entry.inspect_err(|_| reading.lack()).ok())
}

#[cfg(test)]
mod tests;
