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
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::{Value, json};

    use super::{CHANGED, NO_PLAN, QUERY, reached_limit, read};
    use crate::{Limit, LimitKind, Report, Step};

    /// What `codex app-server` prints before the answer: that to the first request, and news.
    const BEFORE: &str = "{\"id\":1,\"result\":{\"userAgent\":\"codex\"}}\n\
                          {\"method\":\"account/updated\",\"params\":{\"authMode\":\"chatgpt\"}}\n";

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn answered(answer: &Value) -> Result<Report, String> {
        read(format!("{BEFORE}{answer}\n").as_bytes())
    }

    fn with_limits(limits: &Value) -> Result<Report, String> {
        answered(&json!({ "id": 2, "result": { "rateLimits": limits } }))
    }

    fn window(percent: &Value, minutes: &Value, resets_at: &Value) -> Value {
        json!({ "usedPercent": percent, "windowDurationMins": minutes, "resetsAt": resets_at })
    }

    /// The only limit of an answer with a window of this length.
    fn one(minutes: &Value) -> (LimitKind, String) {
        let window = window(&json!(1), minutes, &json!(null));
        let limit = with_limits(&json!({ "primary": window })).unwrap().limits;
        (limit[0].kind, limit[0].name.clone())
    }

    #[test]
    fn it_introduces_itself_then_asks_and_ends_with_the_answer() {
        let dialog = QUERY.dialog.unwrap();
        let next = |line: Value| (dialog.next)(line.to_string().as_bytes());
        let lines = |text: &str| -> Vec<Value> {
            assert!(text.ends_with('\n'), "{text}");
            let lines = text.lines().map(|line| serde_json::from_str(line).unwrap());
            lines.collect()
        };

        let hello = &lines(dialog.opening)[..];
        assert_eq!(hello.len(), 1);
        assert_eq!(hello[0]["method"], "initialize");
        assert_eq!(hello[0]["id"], 1);
        assert_eq!(hello[0]["params"]["clientInfo"]["name"], "nook");

        let Step::Say(question) = next(json!({ "id": 1, "result": {} })) else {
            panic!("it asks nothing");
        };
        let expected = [
            json!({ "method": "initialized" }),
            json!({ "id": 2, "method": "account/rateLimits/read" }),
        ];
        assert_eq!(lines(question), expected);

        for other in [
            json!({ "method": "account/rateLimits/updated", "params": {} }),
            json!({ "id": 1, "method": "a/question", "params": {} }),
            json!({ "id": 2, "method": "a/question", "params": {} }),
            json!("text"),
        ] {
            assert_eq!(next(other.clone()), Step::Wait, "{other}");
        }
        assert_eq!((dialog.next)(b"not JSON"), Step::Wait);
        for last in [
            json!({ "id": 2, "result": {} }),
            json!({ "id": 2, "error": { "code": -32600, "message": "no" } }),
            json!({ "id": 1, "error": { "code": -32600, "message": "no" } }),
        ] {
            assert_eq!(next(last.clone()), Step::End, "{last}");
        }
    }

    #[test]
    fn an_answer_has_both_windows_and_the_one_that_is_used_most_is_marked() {
        let limits = |five_hours: f64, week: f64| {
            json!({
                "limitId": "codex",
                "limitName": null,
                "primary": window(&json!(five_hours), &json!(300), &json!(1_797_960_000)),
                "secondary": window(&json!(week), &json!(10_080), &json!(1_798_500_000)),
                "credits": { "hasCredits": false, "unlimited": false, "balance": null },
                "planType": "plus",
                "rateLimitReachedType": null,
            })
        };
        let limit = |kind, name: &str, percent, resets_at| Limit {
            kind,
            name: name.to_owned(),
            percent,
            resets_at: Some(at(resets_at)),
            is_active: false,
            is_near: false,
        };
        let session = limit(LimitKind::FiveHours, "5 hours", 43, 1_797_960_000);
        let week = limit(LimitKind::Week, "week", 80, 1_798_500_000);
        let expected = Report {
            limits: vec![
                session,
                Limit {
                    is_active: true,
                    is_near: true,
                    ..week
                },
            ],
            credits: Some(false),
        };
        assert_eq!(with_limits(&limits(42.5, 80.0)), Ok(expected));

        for (shares, marked) in [((79.0, 12.0), [true, false]), ((12.0, 12.0), [true, false])] {
            let report = with_limits(&limits(shares.0, shares.1)).unwrap();
            let marks: Vec<_> = report.limits.iter().map(|it| it.is_active).collect();
            assert_eq!(marks, marked, "{shares:?}");
            assert!(!report.limits[0].is_near);
        }
    }

    #[test]
    fn a_window_is_called_by_its_length_or_as_codex_calls_it() {
        for (minutes, kind, name) in [
            (json!(300), LimitKind::FiveHours, "5 hours"),
            (json!(10_080), LimitKind::Week, "week"),
            (json!(43_200), LimitKind::Other, "30 days"),
            (json!(1440), LimitKind::Other, "day"),
            (json!(120), LimitKind::Other, "2 hours"),
            (json!(60), LimitKind::Other, "hour"),
            (json!(299), LimitKind::Other, "299 minutes"),
            (json!(null), LimitKind::Other, "primary"),
        ] {
            assert_eq!(one(&minutes), (kind, name.to_owned()), "{minutes}");
        }
        let second = json!({ "secondary": { "usedPercent": 3 } });
        assert_eq!(with_limits(&second).unwrap().limits[0].name, "secondary");
    }

    #[test]
    fn limits_of_only_one_model_are_told_from_those_of_the_plan() {
        let of = |id: &str, name: Value| {
            let week = window(&json!(100), &json!(10_080), &json!(null));
            let limits = json!({ "limitId": id, "limitName": name, "primary": week });
            let limit = with_limits(&limits).unwrap().limits.remove(0);
            (limit.kind, limit.name)
        };
        let other = |name: &str| (LimitKind::Other, name.to_owned());
        assert_eq!(of("codex_x", json!("X \u{1b}[31m1\n")), other("week (X 1)"));
        assert_eq!(of("codex_x", json!(null)), other("week (codex_x)"));
        assert_eq!(of("codex", json!("All")), (LimitKind::Week, "week".into()));
    }

    #[test]
    fn credits_pay_if_there_are_some_and_no_limit_is_reached() {
        let credits = |has: bool, unlimited: bool, reached: Value| {
            let limits = json!({
                "credits": { "hasCredits": has, "unlimited": unlimited },
                "rateLimitReachedType": reached,
            });
            with_limits(&limits).unwrap().credits
        };
        assert_eq!(credits(false, false, json!(null)), Some(false));
        assert_eq!(credits(true, false, json!(null)), Some(true));
        assert_eq!(credits(false, true, json!(null)), Some(true));
        assert_eq!(credits(true, true, json!("a_reason")), Some(false));
        let primary = json!({ "primary": { "usedPercent": 3 } });
        assert_eq!(with_limits(&primary).unwrap().credits, None);
    }

    #[test]
    fn a_refusal_says_why_and_an_answer_without_limits_is_no_report() {
        let refused = json!({ "id": 2, "error": {
            "code": -32600, "message": "authentication\nrequired\u{7}",
        } });
        let why = "Codex reports no limits: authentication required";
        assert_eq!(answered(&refused), Err(why.to_owned()));
        let nothing = json!({ "primary": null, "secondary": null, "credits": null });
        assert_eq!(with_limits(&nothing), Err(NO_PLAN.to_owned()));
    }

    #[test]
    fn a_changed_shape_is_never_read_as_a_number() {
        for (percent, minutes, resets_at) in [
            (json!(null), json!(300), json!(1)),
            (json!("5"), json!(300), json!(1)),
            (json!(-1), json!(300), json!(1)),
            (json!(5), json!("300"), json!(1)),
            (json!(5), json!(300), json!("soon")),
            (json!(5), json!(300), json!(i64::MAX)),
        ] {
            let window = window(&percent, &minutes, &resets_at);
            let limits = json!({ "primary": { "usedPercent": 1 }, "secondary": window });
            assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{limits}");
        }
        for answer in [
            json!({ "id": 2, "result": {} }),
            json!({ "id": 2, "result": { "rateLimits": null } }),
            json!({ "id": 2 }),
        ] {
            assert_eq!(answered(&answer), Err(CHANGED.to_owned()), "{answer}");
        }
        for output in ["", "5% used", BEFORE] {
            assert_eq!(read(output.as_bytes()), Err(CHANGED.to_owned()), "{output}");
        }
    }

    /// The line with which a turn ended with this error.
    fn ended(error: &Value) -> String {
        let payload = json!({ "type": "task_complete", "error": error });
        json!({ "type": "event_msg", "payload": payload }).to_string()
    }

    fn at_the_limit() -> String {
        ended(&json!({ "message": "You’ve hit it.", "codex_error_info": "usage_limit_exceeded" }))
    }

    /// The numbers in a transcript, with these shares and ends of the 5 hours and the week.
    fn counted(windows: [(f64, Value); 2]) -> String {
        let [primary, secondary] = windows;
        let window = |(percent, resets_at): (f64, Value), minutes: u32| json!({ "used_percent": percent, "window_minutes": minutes, "resets_at": resets_at });
        let limits = json!({
            "limit_id": "codex",
            "limit_name": null,
            "primary": window(primary, 300),
            "secondary": window(secondary, 10_080),
            "credits": { "has_credits": false, "unlimited": false, "balance": null },
            "rate_limit_reached_type": null,
        });
        let payload = json!({ "type": "token_count", "info": null, "rate_limits": limits });
        json!({ "type": "event_msg", "payload": payload }).to_string()
    }

    /// The limit at which a turn with these lines stopped, and its end in seconds, or 0 if nobody
    /// knows that.
    fn stopped(lines: &[&str]) -> Option<(LimitKind, u64)> {
        let limit = reached_limit(lines.join("\n").as_bytes())?;
        assert_eq!(limit.agent.name(), "codex");
        let ends_at = limit.ends_at.unwrap_or(UNIX_EPOCH);
        let ends_at = ends_at.duration_since(UNIX_EPOCH).unwrap();
        Some((limit.kind, ends_at.as_secs()))
    }

    #[test]
    fn a_turn_that_ended_at_a_limit_names_the_one_that_is_used_up() {
        let limit = at_the_limit();
        for (windows, expected) in [
            (
                [(100.0, json!(500)), (12.0, json!(900))],
                Some((LimitKind::FiveHours, 500)),
            ),
            (
                [(99.0, json!(500)), (100.0, json!(900))],
                Some((LimitKind::Week, 900)),
            ),
            (
                [(100.0, json!(500)), (100.0, json!(900))],
                Some((LimitKind::Week, 900)),
            ),
            (
                [(100.0, json!(901)), (100.0, json!(900))],
                Some((LimitKind::FiveHours, 901)),
            ),
            ([(99.0, json!(500)), (99.0, json!(900))], None),
            // Nobody knows when one of them ends, so nobody knows when an agent can work.
            (
                [(100.0, json!(500)), (100.0, json!(null))],
                Some((LimitKind::Week, 0)),
            ),
            (
                [(100.0, json!(null)), (100.0, json!(900))],
                Some((LimitKind::FiveHours, 0)),
            ),
            (
                [(100.0, json!(500)), (99.0, json!(null))],
                Some((LimitKind::FiveHours, 500)),
            ),
        ] {
            let numbers = counted(windows);
            assert_eq!(stopped(&[&numbers, &limit]), expected, "{numbers}");
        }
    }

    #[test]
    fn a_limit_is_the_reason_only_if_the_conversation_ends_with_it() {
        let numbers = counted([(100.0, json!(500)), (12.0, json!(900))]);
        let low = counted([(1.0, json!(500)), (12.0, json!(900))]);
        let limit = at_the_limit();
        let expected = Some((LimitKind::FiveHours, 500));
        let context = r#"{"type":"turn_context","payload":{}}"#;
        let item = r#"{"type":"response_item","payload":{"type":"message"}}"#;
        let said = r#"{"type":"event_msg","payload":{"type":"user_message"}}"#;
        let cut_off = "ant\"}";

        let all = [cut_off, item, &low, &numbers, context, &limit, context, ""];
        assert_eq!(stopped(&all), expected);
        assert_eq!(stopped(&[&numbers, &limit, &low]), expected);
        for after in [item, said] {
            assert_eq!(stopped(&[&numbers, &limit, after]), None, "{after}");
            assert_eq!(stopped(&[&numbers, after, &limit]), None, "{after}");
        }
        assert_eq!(stopped(&[&numbers, &limit, &limit]), None);
        assert_eq!(stopped(&[&numbers]), None);
        assert_eq!(stopped(&[&limit]), None);
        assert_eq!(stopped(&[]), None);
    }

    #[test]
    fn what_does_not_prove_a_limit_is_none() {
        let numbers = counted([(100.0, json!(500)), (12.0, json!(900))]);
        for error in [
            json!(null),
            json!({ "message": "You’ve hit your usage limit." }),
            json!({ "message": "", "codex_error_info": "server_overloaded" }),
            json!({ "message": "", "codex_error_info": { "other": 1 } }),
        ] {
            let ended = ended(&error);
            assert_eq!(stopped(&[&numbers, &ended]), None, "{error}");
            // It ended in another way after the limit.
            assert_eq!(stopped(&[&numbers, &at_the_limit(), &ended]), None);
        }
        let other_event = at_the_limit().replace("task_complete", "a_new_event");
        assert_eq!(stopped(&[&numbers, &other_event]), None);
        let empty = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#;
        assert_eq!(stopped(&[&numbers, empty, &at_the_limit()]), None);
    }
}
