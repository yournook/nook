//! See section 1.14 of `docs/agent-behavior.md`.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;
use serde::Deserialize;

use crate::file::each_line;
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
    message: Message,
}

#[derive(Debug, Deserialize)]
struct Message {
    id: String,
    model: String,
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

#[derive(Debug, Default)]
struct Read {
    /// By the ID of the answer, because each of its blocks has a line.
    answers: HashMap<String, Used>,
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
    let mut read = Read::default();
    for transcript in run.conversations.iter().filter_map(|it| it.transcript) {
        read.transcript(transcript, run.since)?;
        for subagent in subagents(transcript)? {
            read.answers_in(&subagent, run.since, |_| {})?;
        }
    }
    let answers = read.answers.into_values().sum::<Used>();
    // One transcript can have been copied into another one, with its sums.
    let sums = read.sums.filter(|_| run.conversations.len() == 1);
    let Some(sums) = sums else {
        return Ok(answers.tokens(false));
    };
    let used = sums.used.or_more(answers);
    // An answer that the sums lack makes them too small.
    let is_exact = run.is_whole && sums.are_last && used == sums.used;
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
        self.answers_in(path, since, |line| match line {
            Seen::OfRun => has_begun = true,
            Seen::Answer => are_last = false,
            Seen::Sums(sums) if has_begun => (last, are_last) = (Some(sums), true),
            Seen::Sums(sums) => before = Some(sums),
        })?;
        let earlier = before.map_or_default(|sums| sums.used());
        self.sums = last.and_then(|sums| {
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
        each_line(path, |line| {
            let Ok(Line { kind, timestamp }) = serde_json::from_slice(line) else {
                return;
            };
            let is_of_run = timestamp.is_some_and(|at| SystemTime::from(at) >= since);
            if is_of_run {
                see(Seen::OfRun);
            }
            match kind.as_str() {
                "cost-state" => {
                    if let Ok(sums) = serde_json::from_slice(line) {
                        see(Seen::Sums(sums));
                    }
                }
                "assistant" if is_of_run => {
                    if let Ok(Assistant { message }) = serde_json::from_slice(line)
                        && message.model != NO_MODEL
                    {
                        self.answers.insert(message.id, message.usage.into());
                        see(Seen::Answer);
                    }
                }
                _ => {}
            }
        })
    }
}

enum Seen {
    OfRun,
    Answer,
    Sums(CostState),
}

/// The transcripts of the subagents, next to that of the agent.
fn subagents(transcript: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(transcript.with_extension("").join("subagents")) {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Vec::new());
        }
        entries => entries?,
    };
    let paths = entries.map(|entry| entry.map(|entry| entry.path()));
    let is_transcript = |path: &PathBuf| path.extension() == Some(OsStr::new("jsonl"));
    paths
        .filter(|path| path.as_ref().map_or(true, is_transcript))
        .collect()
}

#[cfg(test)]
mod tests;
