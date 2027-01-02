//! The plugin of nook writes down what `OpenCode` says about its tokens, see section 4.11 of
//! `docs/agent-behavior.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use serde::Deserialize;

use crate::file::Reading;
use crate::tokens::Used;
use crate::{RunRecords, Tokens};

/// In the directory of the plugin, which adds to it.
pub(super) const FILE: &str = "tokens.jsonl";

const RUN: &str = "run";

/// The options with which `OpenCode` goes on in a session.
const CONTINUING: [&str; 4] = ["-c", "--continue", "-s", "--session"];

/// What the file begins with. A person can choose any session in a conversation, and the one of
/// other agents is new unless their arguments name one.
pub(super) fn beginning(args: &[String]) -> String {
    let mut options = args.iter().take_while(|&arg| arg != "--");
    let continues = options.clone().any(|arg| {
        let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        // The ID can stand right behind the short one.
        CONTINUING.contains(&name) || (arg.starts_with("-s") && !arg.starts_with("--"))
    });
    let is_new = !continues && options.any(|arg| arg == RUN);
    format!("{{\"type\":\"nook.started\",\"is_new\":{is_new}}}\n")
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Line {
    #[serde(rename = "nook.started")]
    Started { is_new: bool },
    /// The plugin heard nothing after this.
    #[serde(rename = "nook.lost")]
    Lost,
    #[serde(rename = "session.created")]
    Created { data: Of },
    /// Of the session of the agent: the request for its title is over, and what that used is in the
    /// sum.
    #[serde(rename = "session.renamed")]
    Renamed { data: Of },
    #[serde(rename = "session.step.started")]
    StepStarted { data: Step },
    #[serde(rename = "session.step.ended", alias = "session.step.failed")]
    StepEnded { data: Step },
    #[serde(rename = "session.usage.updated")]
    Sum { data: Told },
}

#[derive(Debug, Deserialize)]
struct Of {
    #[serde(rename = "sessionID")]
    session: String,
}

#[derive(Debug, Deserialize)]
struct Step {
    #[serde(rename = "sessionID")]
    session: String,
    #[serde(rename = "assistantMessageID")]
    message: String,
    #[serde(default)]
    cost: f64,
    tokens: Option<Parts>,
}

#[derive(Debug, Deserialize)]
struct Told {
    #[serde(rename = "sessionID")]
    session: String,
    #[serde(default)]
    cost: f64,
    tokens: Parts,
}

/// They do not overlap. A number that the provider did not tell is 0.
#[derive(Debug, Clone, Copy, Deserialize)]
struct Parts {
    input: u64,
    output: u64,
    reasoning: u64,
    cache: Cache,
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct Cache {
    read: u64,
    write: u64,
}

impl Parts {
    fn used(self, cost: f64) -> Used {
        Used {
            input: self.input,
            cache_read: self.cache.read,
            cache_written: self.cache.write,
            output: self.output.saturating_add(self.reasoning),
            reasoning: self.reasoning,
            cost,
        }
    }
}

/// `OpenCode` asks for it beside the first answer, and ends without waiting for it.
#[derive(Debug, Default)]
enum Title {
    /// The session is not that of the agent, but of a subagent.
    #[default]
    NotWanted,
    Missing,
    Told,
}

#[derive(Debug, Default)]
struct Session {
    title: Title,
    /// Whether it began in this run. Its sums have earlier ones in them otherwise.
    is_new: bool,
    /// The steps that have not ended.
    open: BTreeSet<String>,
    steps: Used,
    /// What the session had used before this run, as far as that is known.
    before: Option<Used>,
    last: Option<Used>,
    /// How many steps have ended after it.
    steps_since: u32,
    /// Whether a step told nothing, or told tokens without a cost.
    lacks_step: bool,
    lacks_cost: bool,
}

impl Session {
    fn end_step(&mut self, step: &Step) {
        self.open.remove(&step.message);
        let used = step.tokens.map(|tokens| tokens.used(step.cost));
        let used = used.unwrap_or_default();
        self.lacks_step |= used == Used::default();
        self.lacks_cost |= used.cost == 0.0;
        self.steps += used;
        self.steps_since += 1;
    }

    /// A step that is tried again can keep its name.
    fn start_step(&mut self, message: String) {
        self.lacks_step |= !self.open.insert(message);
    }

    /// The first sum of an old session also has what came before this run, and perhaps a title or a
    /// compaction of this run, which nobody can tell from that.
    fn sum(&mut self, sum: Used) {
        if !self.is_new && self.before.is_none() {
            self.before = Some(sum.since(self.steps).unwrap_or(sum));
        }
        self.last = Some(sum);
        self.steps_since = 0;
    }

    fn used(&self) -> Used {
        let before = self.before.unwrap_or_default();
        let sums = self.last.and_then(|last| last.since(before));
        sums.unwrap_or_default().or_more(self.steps)
    }

    fn is_whole(&self) -> bool {
        let has_all_steps = self.open.is_empty() && !self.lacks_step && self.steps_since == 0;
        let beside_steps = { self.last }.and_then(|last| last.since(self.steps));
        let has_title = |beside: Used| match self.title {
            Title::NotWanted => true,
            Title::Missing => false,
            Title::Told => beside.has_tokens(),
        };
        self.is_new && has_all_steps && beside_steps.is_some_and(has_title)
    }
}

pub(super) fn tokens(run: &RunRecords<'_>) -> io::Result<Tokens> {
    let mut sessions: BTreeMap<String, Session> = BTreeMap::new();
    let mut first_is_new = false;
    let mut is_lost = false;
    let reading = Reading::within(run.limit);
    reading.each_line(&run.files.join(FILE), |line| {
        let Ok(line) = serde_json::from_slice::<Line>(line) else {
            return reading.lack();
        };
        let is_of_agent = sessions.is_empty();
        let new = Session {
            title: if is_of_agent {
                Title::Missing
            } else {
                Title::NotWanted
            },
            is_new: first_is_new && is_of_agent,
            ..Session::default()
        };
        match line {
            Line::Started { is_new } => first_is_new = is_new,
            Line::Lost => is_lost = true,
            Line::Created { data } => sessions.entry(data.session).or_insert(new).is_new = true,
            Line::Renamed { data } => {
                sessions.entry(data.session).or_insert(new).title = Title::Told;
            }
            Line::StepStarted { data } => {
                let session = sessions.entry(data.session).or_insert(new);
                session.start_step(data.message);
            }
            Line::StepEnded { data } => {
                let session = sessions.entry(data.session.clone()).or_insert(new);
                session.end_step(&data);
            }
            Line::Sum { data } => {
                let session = sessions.entry(data.session).or_insert(new);
                session.sum(data.tokens.used(data.cost));
            }
        }
    })?;
    let used = sessions.values().map(Session::used).sum::<Used>();
    let has_all = reading.has_all() && !is_lost;
    let is_exact = run.is_whole && has_all && sessions.values().all(Session::is_whole);
    let knows_cost = !sessions.values().any(|session| session.lacks_cost);
    let tokens = used.tokens(is_exact);
    Ok(Tokens {
        total: tokens.total.unless_zero(),
        input: tokens.input.unless_zero(),
        cache_read: tokens.cache_read.unless_zero(),
        cache_written: tokens.cache_written.unless_zero(),
        output: tokens.output.unless_zero(),
        reasoning: tokens.reasoning,
        cost_micro_usd: used.cost(is_exact && knows_cost).unless_zero(),
    })
}

#[cfg(test)]
mod tests;
