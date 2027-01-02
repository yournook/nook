//! See section 1.14 of `docs/agent-behavior.md`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;
use serde::Deserialize;

use crate::file::Reading;
use crate::tokens::Used;
use crate::{RunRecords, Tokens};

/// The model of what Claude Code says itself in the place of an answer, such as an error.
const NO_MODEL: &str = "<synthetic>";

#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<Timestamp>,
}

#[derive(Debug, Deserialize)]
struct Assistant {
    /// That of the [`Request`].
    #[serde(rename = "requestRef")]
    request: Option<String>,
    message: Message,
}

/// Each attempt has one, but not what Claude Code asks for beside the conversation, such as a
/// summary.
#[derive(Debug, Deserialize)]
struct Request {
    id: String,
}

#[derive(Debug, Deserialize)]
struct Message {
    id: String,
    model: String,
    /// Not there if the answer was cut off. Its usage is then that of its beginning.
    stop_reason: Option<String>,
    usage: Usage,
}

#[derive(Debug, Deserialize)]
struct Usage {
    input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    output_tokens: u64,
    output_tokens_details: Option<Details>,
}

#[derive(Debug, Deserialize)]
struct Details {
    #[serde(default)]
    thinking_tokens: u64,
}

impl From<Usage> for Used {
    fn from(usage: Usage) -> Self {
        let details = usage.output_tokens_details;
        Self {
            input: usage.input_tokens,
            cache_read: usage.cache_read_input_tokens,
            cache_written: usage.cache_creation_input_tokens,
            output: usage.output_tokens,
            reasoning: details.map_or(0, |details| details.thinking_tokens),
            cost: 0.0,
        }
    }
}

/// The sums of the whole conversation, which Claude Code adds to the transcript when it ends.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CostState {
    #[serde(rename = "totalCostUSD")]
    cost: f64,
    #[serde(default)]
    has_unknown_model_cost: bool,
    model_usage: HashMap<String, ModelUsage>,
}

#[expect(clippy::struct_field_names, reason = "the lines have these names")]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelUsage {
    input_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    output_tokens: u64,
    #[serde(default)]
    thinking_tokens: u64,
}

impl CostState {
    fn used(&self) -> Used {
        let models = self.model_usage.values().map(|model| Used {
            input: model.input_tokens,
            cache_read: model.cache_read_input_tokens,
            cache_written: model.cache_creation_input_tokens,
            output: model.output_tokens,
            reasoning: model.thinking_tokens,
            cost: 0.0,
        });
        Used {
            cost: self.cost,
            ..models.sum()
        }
    }
}

#[derive(Debug)]
struct Read {
    reading: Reading,
    /// By the ID of the answer, because each of its blocks has a line.
    answers: HashMap<String, Used>,
    /// Those without a whole answer. What they used is in no sum, or only a part of it.
    open: HashSet<String>,
    /// What the sums of Claude Code say about the run.
    sums: Option<Sums>,
}

#[derive(Debug, Clone, Copy)]
struct Sums {
    used: Used,
    knows_cost: bool,
    /// Whether no answer came after them.
    are_last: bool,
}

pub(super) fn tokens(run: &RunRecords<'_>) -> io::Result<Tokens> {
    let mut read = Read {
        reading: Reading::within(run.limit),
        answers: HashMap::new(),
        open: HashSet::new(),
        sums: None,
    };
    let transcripts = run.conversations.iter().filter_map(|it| it.transcript);
    for transcript in transcripts.clone() {
        read.transcript(transcript, run.since)?;
    }
    // After those of the agent itself, because there can be more than the limit allows.
    for subagent in transcripts
        .flat_map(|transcript| subagents(transcript, &read.reading))
        .collect::<Vec<_>>()
    {
        if read.answers_in(&subagent, run.since, |_| {}).is_err() {
            read.reading.lack();
        }
    }
    let has_all = read.reading.has_all() && read.open.is_empty();
    let answers = read.answers.into_values().sum::<Used>();
    // One transcript can have been copied into another one, with its sums.
    let sums = read.sums.filter(|_| run.conversations.len() == 1);
    let Some(sums) = sums else {
        return Ok(answers.tokens(false));
    };
    let used = sums.used.or_more(answers);
    // An answer that the sums lack makes them too small.
    let is_exact = run.is_whole && has_all && sums.are_last && used == sums.used;
    Ok(Tokens {
        cost_micro_usd: used.cost(is_exact && sums.knows_cost),
        ..used.tokens(is_exact)
    })
}

impl Read {
    /// The sums have no time. Those in front of the first line of this run are of the one before.
    fn transcript(&mut self, path: &Path, since: SystemTime) -> io::Result<()> {
        let mut before = None;
        let mut last = None;
        let mut has_begun = false;
        let mut are_last = false;
        let mut can_read = true;
        self.answers_in(path, since, |line| match line {
            Seen::OfRun => has_begun = true,
            Seen::Answer => are_last = false,
            Seen::Sums(None) => can_read = false,
            Seen::Sums(sums) if has_begun => (last, are_last) = (sums, true),
            Seen::Sums(sums) => before = sums,
        })?;
        let earlier = before.map_or_default(|sums| sums.used());
        // Without all of them, nobody knows which are of the run before.
        self.sums = last.filter(|_| can_read).and_then(|sums| {
            Some(Sums {
                used: sums.used().since(earlier)?,
                knows_cost: !sums.has_unknown_model_cost,
                are_last,
            })
        });
        Ok(())
    }

    fn answers_in(
        &mut self,
        path: &Path,
        since: SystemTime,
        mut see: impl FnMut(Seen),
    ) -> io::Result<()> {
        let Self {
            reading,
            answers,
            open,
            ..
        } = self;
        reading.each_line(path, |line| {
            let Ok(Line { kind, timestamp }) = serde_json::from_slice(line) else {
                return reading.lack();
            };
            let is_of_run = timestamp.is_some_and(|at| SystemTime::from(at) >= since);
            if is_of_run {
                see(Seen::OfRun);
            }
            match kind.as_str() {
                "cost-state" => see(Seen::Sums(serde_json::from_slice(line).ok())),
                "api-request" if is_of_run => match serde_json::from_slice(line) {
                    Ok(Request { id }) => {
                        open.insert(id);
                    }
                    Err(_) => reading.lack(),
                },
                "assistant" if is_of_run => match serde_json::from_slice(line) {
                    Ok(Assistant { message, .. }) if message.model == NO_MODEL => {}
                    Ok(Assistant { request, message }) => {
                        if message.stop_reason.is_none() {
                            open.insert(message.id.clone());
                        } else {
                            open.remove(&message.id);
                            request.inspect(|request| {
                                open.remove(request);
                            });
                        }
                        answers.insert(message.id, message.usage.into());
                        see(Seen::Answer);
                    }
                    Err(_) => reading.lack(),
                },
                _ => {}
            }
        })
    }
}

enum Seen {
    OfRun,
    Answer,
    /// `None` if they have another form.
    Sums(Option<CostState>),
}

/// The transcripts of the subagents, next to that of the agent. What cannot be read is lacking.
fn subagents(transcript: &Path, reading: &Reading) -> Vec<PathBuf> {
    let entries = match fs::read_dir(transcript.with_extension("").join("subagents")) {
        Ok(entries) => entries,
        Err(error) => {
            if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
                reading.lack();
            }
            return Vec::new();
        }
    };
    let entries = entries.take_while(|_| reading.goes_on());
    let paths = entries.filter_map(|entry| entry.inspect_err(|_| reading.lack()).ok());
    { paths.map(|entry| entry.path()) }
        .filter(|path| path.extension() == Some(OsStr::new("jsonl")))
        .collect()
}

#[cfg(test)]
mod tests;
