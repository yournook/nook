//! How Codex tells how much of its plan is used, and that a limit is reached, see section 2.7
//! of `docs/agent-behavior.md`.
//!
//! `codex app-server` is asked over its standard input, one JSON value in each line. It gets
//! no conversation to work on, so it changes none.

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;

use crate::text::short_line;
use crate::usage::{NEAR, whole_percent};
use crate::{Dialog, Kind, Limit, LimitKind, ReachedLimit, Report, Step, UsageQuery};

use super::Codex;

/// Codex answers nothing else before this.
const HELLO: &str = concat!(
    r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"nook","title":"Nook","version":""#,
    env!("CARGO_PKG_VERSION"),
    "\"}}}\n"
);

const QUESTION: &str = concat!(
    r#"{"method":"initialized"}"#,
    "\n",
    r#"{"id":2,"method":"account/rateLimits/read"}"#,
    "\n"
);

const CHANGED: &str = "The answer of Codex has a form that this version of nook does not know.";
const NO_PLAN: &str = "Codex reports no limits. That takes a login with ChatGPT, not an API key.";

/// The limits that hold for everything that Codex does. The others have another ID.
const MAIN: &str = "codex";

pub(super) const QUERY: UsageQuery = UsageQuery {
    args: &["app-server"],
    env: &[],
    dialog: Some(Dialog {
        opening: HELLO,
        next,
    }),
    read,
};

/// What Codex says to a request of Nook. It also sends requests and news of its own, which
/// have a `method`.
#[derive(Debug, Deserialize)]
struct Answer {
    id: u32,
    method: Option<String>,
    result: Option<Value>,
    error: Option<Refusal>,
}

#[derive(Debug, Deserialize)]
struct Refusal {
    message: String,
}

fn answer(line: &[u8]) -> Option<Answer> {
    let answer: Answer = serde_json::from_slice(line).ok()?;
    answer.method.is_none().then_some(answer)
}

fn next(line: &[u8]) -> Step {
    match answer(line) {
        None => Step::Wait,
        Some(Answer {
            id: 1, error: None, ..
        }) => Step::Say(QUESTION),
        Some(_) => Step::End,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Told {
    rate_limits: Limits,
}

/// The limits, which have other names in a transcript than in an answer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    #[serde(alias = "limit_id")]
    limit_id: Option<String>,
    #[serde(alias = "limit_name")]
    limit_name: Option<String>,
    primary: Option<Window>,
    secondary: Option<Window>,
    credits: Option<Credits>,
    #[serde(alias = "rate_limit_reached_type")]
    rate_limit_reached_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    #[serde(alias = "used_percent")]
    used_percent: f64,
    #[serde(rename = "windowDurationMins", alias = "window_minutes")]
    minutes: Option<u32>,
    /// In seconds since the epoch.
    #[serde(alias = "resets_at")]
    resets_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credits {
    #[serde(alias = "has_credits")]
    has_credits: bool,
    unlimited: bool,
}

/// The report in `output`, or why there is none. There is none if anything is not as expected.
fn read(output: &[u8]) -> Result<Report, String> {
    let mut answers = output.split(|&byte| byte == b'\n').filter_map(answer);
    let last = answers.next_back().ok_or(CHANGED)?;
    if let Some(Refusal { message }) = last.error {
        let why = short_line(&message);
        return Err(format!("Codex reports no limits: {why}"));
    }
    let told = Told::deserialize(last.result.unwrap_or_default()).map_err(|_| CHANGED)?;
    let report = told.rate_limits.report().ok_or(CHANGED)?;
    if report.limits.is_empty() && report.credits.is_none() {
        return Err(NO_PLAN.to_owned());
    }
    Ok(report)
}

impl Limits {
    /// The report, or `None` if a share or a time is not one.
    fn report(self) -> Option<Report> {
        // With a limit that is reached, credits do not pay, whatever is left of them.
        let is_reached = self.rate_limit_reached_type.is_some();
        let pays = |credits: Credits| !is_reached && (credits.has_credits || credits.unlimited);
        let of = self.limit_id.filter(|id| id != MAIN);
        let of = of.map(|id| short_line(self.limit_name.as_ref().unwrap_or(&id)));
        let windows = [("primary", self.primary), ("secondary", self.secondary)];
        let windows = windows
            .into_iter()
            .filter_map(|(role, it)| Some((role, it?)));
        let limits = windows.map(|(role, window)| window.limit(role, of.as_deref()));
        let mut limits = limits.collect::<Option<Vec<_>>>()?;
        // Codex marks none, so it is the one of which the most is used.
        let most = limits.iter().map(|limit| limit.percent).max();
        if let Some(limit) = limits.iter_mut().find(|it| Some(it.percent) == most) {
            limit.is_active = true;
        }
        Some(Report {
            limits,
            credits: self.credits.map(pays),
        })
    }
}

impl Window {
    /// The limit that Codex calls `role`, for everything or only for what is called `of`.
    fn limit(self, role: &str, of: Option<&str>) -> Option<Limit> {
        let percent = whole_percent(self.used_percent)?;
        let (kind, name) = match self.minutes {
            Some(300) => (LimitKind::FiveHours, "5 hours".to_owned()),
            Some(10_080) => (LimitKind::Week, "week".to_owned()),
            Some(minutes) => (LimitKind::Other, length(minutes)),
            None => (LimitKind::Other, role.to_owned()),
        };
        let (kind, name) = match of {
            Some(of) => (LimitKind::Other, format!("{name} ({of})")),
            None => (kind, name),
        };
        let resets_at = match self.resets_at {
            Some(at) => Some(Timestamp::from_second(at).ok()?.into()),
            None => None,
        };
        Some(Limit {
            kind,
            name,
            percent,
            resets_at,
            is_active: false,
            is_near: percent >= NEAR,
        })
    }
}

/// The length of a window in the largest unit that it is a whole number of.
fn length(minutes: u32) -> String {
    match minutes {
        60 => "hour".to_owned(),
        1440 => "day".to_owned(),
        _ if minutes.is_multiple_of(1440) => format!("{} days", minutes / 1440),
        _ if minutes.is_multiple_of(60) => format!("{} hours", minutes / 60),
        _ => format!("{minutes} minutes"),
    }
}

/// The limit at which the last turn in `transcript` stopped, if it did. The turn ends with an
/// error that has no time. The numbers that came before it say which limit is used up.
pub(super) fn reached_limit(transcript: &[u8]) -> Option<ReachedLimit> {
    let lines = transcript.rsplit(|&byte| byte == b'\n');
    let mut has_stopped = false;
    for line in lines.filter_map(|line| serde_json::from_slice::<Value>(line).ok()) {
        let payload = &line["payload"];
        match (line["type"].as_str(), payload["type"].as_str()) {
            (Some("event_msg"), Some("token_count")) => {
                if has_stopped {
                    return used_up(Limits::deserialize(&payload["rate_limits"]).ok()?);
                }
            }
            (Some("event_msg"), Some("task_complete"))
                if !has_stopped
                    && payload["error"]["codex_error_info"] == "usage_limit_exceeded" =>
            {
                has_stopped = true;
            }
            // The conversation went on after the limit or after the numbers.
            (Some("event_msg" | "response_item"), _) => return None,
            _ => {}
        }
    }
    None
}

/// The limit that is used up. If there are several, no agent can work before the last ends, and that
/// can be one whose end nobody knows.
fn used_up(limits: Limits) -> Option<ReachedLimit> {
    let limits = limits.report()?.limits.into_iter();
    let ends = limits
        .filter(|limit| limit.percent >= 100)
        .map(|limit| ReachedLimit {
            agent: Kind::new(&Codex),
            kind: limit.kind,
            ends_at: limit.resets_at,
        });
    ends.max_by_key(|limit| (limit.ends_at.is_none(), limit.ends_at))
}

#[cfg(test)]
mod tests;
