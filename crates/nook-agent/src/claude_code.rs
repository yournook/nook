//! Claude Code of Anthropic. `docs/agent-behavior.md` describes how it behaves.
//!
//! It uses only the last `--settings`, so [`Adapter::start`] merges the settings that Nook
//! adds with those that the user has in `args`.

mod hook;
mod reads;
mod resume;
mod sandbox;
mod transcript;

use serde::Deserialize;
use serde_json::Value;

use crate::text::short_line;
use crate::usage::{NEAR, whole_percent};
use crate::{
    Adapter, CheckRead, Hook, Limit, LimitKind, Login, ReachedLimit, Report, Resume, Sandbox,
    Start, StartContext, UsageQuery,
};

const TEMPLATE: &str = include_str!("claude_code/template.toml");

/// `/usage` calls no model and costs nothing. Safe mode starts no hooks and no plugins of the
/// user, but keeps the login.
const USAGE_ARGS: [&str; 8] = [
    "-p",
    "/usage",
    "--output-format",
    "stream-json",
    "--verbose",
    "--safe-mode",
    "--strict-mcp-config",
    "--no-session-persistence",
];

const CHANGED: &str = "The answer of Claude Code has a form that this version of nook \
                       does not know.";
const NO_PLAN: &str = "Claude Code reports no limits. That takes a login with a plan, not an API \
                       key, and a recent version of Claude Code.";
const NOT_FOUND_OUT: &str = "Claude Code could not get the limits of the plan.";

/// `.claude.json` is not shared, because it says whose account it is, although the MCP servers
/// of the user are in it too.
const LOGIN: Login = Login {
    home: "CLAUDE_CONFIG_DIR",
    sign_in: &["auth", "login"],
    sign_out: &["auth", "logout"],
    shared: &[
        "settings.json",
        "CLAUDE.md",
        "rules",
        "skills",
        "commands",
        "agents",
        "output-styles",
        "hooks",
        "plugins",
        "keybindings.json",
    ],
    deciding: &[
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ],
};

#[derive(Debug)]
pub(crate) struct ClaudeCode;

impl Adapter for ClaudeCode {
    fn name(&self) -> &'static str {
        "claude-code"
    }

    fn title(&self) -> &'static str {
        "Claude Code"
    }

    fn program(&self) -> &'static str {
        "claude"
    }

    fn settings(&self) -> &'static str {
        ".claude"
    }

    fn template(&self, commands: &[&str], sandbox: &Sandbox) -> String {
        let rules = commands
            .iter()
            .map(|command| format!(", {:?}", format!("Bash({command} *)")));
        // Without a value, the option is only an example of how to allow a command.
        let allowed = if commands.is_empty() {
            r#"# "--allowedTools", "Bash(make test *)","#.to_owned()
        } else {
            format!("\"--allowedTools\"{},", rules.collect::<String>())
        };
        TEMPLATE
            .replace("{allowed}", &allowed)
            .replace("{hosts}", &format!("{:?}", sandbox.hosts))
            .replace("{write}", &format!("{:?}", sandbox.write))
            .replace("{localhost}", &sandbox.localhost.to_string())
    }

    fn start(&self, context: &StartContext<'_>) -> Result<Start, String> {
        hook::start(context)
    }

    fn hook(&self) -> Option<Hook> {
        Some(hook::HOOK)
    }

    fn has_sandbox(&self) -> bool {
        true
    }

    fn reads_others(&self) -> Option<CheckRead> {
        Some(reads::check)
    }

    fn usage(&self) -> Option<UsageQuery> {
        Some(UsageQuery {
            args: &USAGE_ARGS,
            // An update in the background would be killed in the middle.
            env: &[("DISABLE_AUTOUPDATER", "1")],
            dialog: None,
            read,
        })
    }

    fn login(&self) -> Option<&'static Login> {
        Some(&LOGIN)
    }

    fn resume(&self) -> Option<Resume> {
        Some(resume::RESUME)
    }

    fn reached_limit(&self, transcript: &[u8]) -> Option<ReachedLimit> {
        transcript::reached_limit(transcript)
    }
}

/// The `limits` of a report.
#[derive(Debug, Deserialize)]
struct Row {
    kind: String,
    percent: f64,
    resets_at: Option<jiff::Timestamp>,
    scope: Option<Scope>,
    severity: Option<String>,
    is_active: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct Scope {
    model: Option<Named>,
    surface: Option<Named>,
}

#[derive(Debug, Deserialize)]
struct Named {
    display_name: String,
}

#[derive(Debug, Deserialize)]
struct Credits {
    is_enabled: bool,
}

/// The report in `output`, which has a JSON value in each line, or why there is none. The
/// shape of the answer is experimental, so there is none if anything is not as expected.
fn read(output: &[u8]) -> Result<Report, String> {
    let mut has_answered = false;
    for line in output.split(|&byte| byte == b'\n') {
        let Ok(line) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(report) = line.get("usage_report").filter(|report| !report.is_null()) {
            return report_of(report);
        }
        has_answered |= line
            .get("local_command")
            .is_some_and(|name| name == "usage");
    }
    Err(if has_answered { NO_PLAN } else { CHANGED }.to_owned())
}

fn report_of(report: &Value) -> Result<Report, String> {
    let rate_limits = report.get("rate_limits").ok_or(CHANGED)?;
    if rate_limits.is_null() {
        return Err(NOT_FOUND_OUT.to_owned());
    }
    let rows = rate_limits.get("limits").ok_or(CHANGED)?;
    let rows = Option::<Vec<Row>>::deserialize(rows).map_err(|_| CHANGED)?;
    let credits = match rate_limits.get("extra_usage") {
        Some(credits) => Option::<Credits>::deserialize(credits).map_err(|_| CHANGED)?,
        None => None,
    };
    let limits = rows.unwrap_or_default().into_iter().map(limit_of);
    let limits = limits.collect::<Option<Vec<_>>>().ok_or(CHANGED)?;
    if limits.is_empty() && credits.is_none() {
        return Err(NO_PLAN.to_owned());
    }
    Ok(Report {
        limits,
        credits: credits.map(|credits| credits.is_enabled),
    })
}

/// The limit of a row, or `None` if its share is not one.
fn limit_of(row: Row) -> Option<Limit> {
    let percent = whole_percent(row.percent)?;
    let (kind, name) = match row.kind.as_str() {
        "session" => (LimitKind::FiveHours, "5 hours".to_owned()),
        "weekly_all" => (LimitKind::Week, "week".to_owned()),
        "weekly_scoped" => (LimitKind::Other, "week".to_owned()),
        other => (LimitKind::Other, short_line(&other.replace('_', " "))),
    };
    let scope = row.scope.and_then(|scope| scope.model.or(scope.surface));
    let name = match scope {
        Some(scope) => format!("{name} ({})", short_line(&scope.display_name)),
        None => name,
    };
    Some(Limit {
        kind,
        name,
        percent,
        resets_at: row.resets_at.map(Into::into),
        is_active: row.is_active.unwrap_or(false),
        is_near: percent >= NEAR || row.severity.is_some_and(|severity| severity != "normal"),
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::{Value, json};

    use super::{CHANGED, ClaudeCode, NO_PLAN, NOT_FOUND_OUT, read};
    use crate::{Adapter as _, Limit, LimitKind, Report, Sandbox};

    /// What Claude Code 2.1.353 answered, without what is not about the limits.
    const RECORDED: &str = include_str!("../../nook-core/tests/fixtures/claude-usage.jsonl");

    fn limit(kind: LimitKind, name: &str, percent: u32, resets_at: u64, is_active: bool) -> Limit {
        Limit {
            kind,
            name: name.to_owned(),
            percent,
            resets_at: Some(UNIX_EPOCH + Duration::from_secs(resets_at)),
            is_active,
            is_near: false,
        }
    }

    /// Reads an answer with these `rate_limits`.
    fn with_limits(rate_limits: &Value) -> Result<Report, String> {
        read_report(&json!({ "rate_limits": rate_limits }))
    }

    fn read_report(report: &Value) -> Result<Report, String> {
        let line = json!({ "type": "assistant", "usage_report": report });
        read(format!("{{\"type\":\"system\"}}\n{line}\n").as_bytes())
    }

    fn row(change: &Value) -> Value {
        let mut row = json!({
            "kind": "session", "group": "session", "percent": 5,
            "resets_at": "2026-12-20T20:10:00+09:00", "scope": null,
            "severity": "normal", "is_active": false,
        });
        for (key, value) in change.as_object().unwrap() {
            row[key] = value.clone();
        }
        row
    }

    fn one(change: &Value) -> Limit {
        let report = with_limits(&json!({ "limits": [row(change)] })).unwrap();
        report.limits[0].clone()
    }

    #[test]
    fn the_recorded_answer_has_every_row_in_its_order() {
        let recorded = Report {
            limits: vec![
                limit(LimitKind::FiveHours, "5 hours", 35, 1_797_765_000, false),
                limit(LimitKind::Week, "week", 52, 1_797_865_200, true),
                limit(LimitKind::Other, "week (Fable)", 0, 1_797_865_200, false),
            ],
            credits: Some(false),
        };
        assert_eq!(read(RECORDED.as_bytes()), Ok(recorded));
    }

    #[test]
    fn a_row_that_nook_does_not_know_keeps_its_name_without_control_characters() {
        let unknown = one(&json!({
            "kind": "monthly_\u{1b}[31mall\u{7}",
            "scope": { "model": null, "surface": { "display_name": "\u{1b}]0;x\u{7}Web\n\u{9b}" } },
        }));
        assert_eq!(unknown.kind, LimitKind::Other);
        assert_eq!(unknown.name, "monthly all (Web)");
    }

    #[test]
    fn a_limit_is_near_from_80_percent_on_or_if_the_report_says_so() {
        assert!(!one(&json!({ "percent": 79 })).is_near);
        assert!(one(&json!({ "percent": 80 })).is_near);
        assert!(one(&json!({ "percent": 10, "severity": "warning" })).is_near);
        let old = one(&json!({ "severity": null, "is_active": null, "resets_at": null }));
        assert!(!old.is_near && !old.is_active);
        assert_eq!(old.resets_at, None);
    }

    #[test]
    fn an_answer_without_limits_is_no_report() {
        let without = r#"{"type":"result","local_command":"usage","result":"Estimated cost"}"#;
        assert_eq!(read(without.as_bytes()), Err(NO_PLAN.to_owned()));
        assert_eq!(
            read_report(&json!({ "rate_limits": null })),
            Err(NOT_FOUND_OUT.to_owned())
        );
        for rows in [json!(null), json!([])] {
            let limits = json!({ "limits": rows, "extra_usage": null });
            assert_eq!(with_limits(&limits), Err(NO_PLAN.to_owned()));
        }
    }

    #[test]
    fn a_changed_shape_is_never_read_as_a_number() {
        let rows = [
            json!({ "percent": null }),
            json!({ "percent": "5" }),
            json!({ "percent": -1 }),
            json!({ "percent": 1e300 }),
            json!({ "kind": 5 }),
            json!({ "resets_at": "soon" }),
        ];
        for change in rows {
            let limits = json!({ "limits": [row(&json!({})), row(&change)] });
            assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{change}");
        }
        for limits in [json!({}), json!({ "limits": {} }), json!([]), json!(5)] {
            assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{limits}");
        }
        assert_eq!(read_report(&json!({})), Err(CHANGED.to_owned()));
        for output in ["", "5% used", "{}", "[1]\n"] {
            assert_eq!(read(output.as_bytes()), Err(CHANGED.to_owned()), "{output}");
        }
    }

    #[test]
    fn the_template_allows_the_commands_of_the_gates_and_nothing_else_of_the_shell() {
        let args_after_the_mode = |commands: &[&str]| {
            let template = ClaudeCode.template(commands, &Sandbox::default());
            let root: toml::Table = template.parse().unwrap();
            let agent = &root["agent"][0];
            assert_eq!(agent["kind"].as_str(), Some(ClaudeCode.name()));
            assert_eq!(agent["command"].as_str(), Some(ClaudeCode.program()));
            let args = agent["args"].as_array().unwrap().iter();
            let args = args.map(|arg| arg.as_str().unwrap().to_owned());
            let after = args.skip_while(|arg| arg != "acceptEdits").skip(1);
            after.collect::<Vec<_>>()
        };
        assert_eq!(
            args_after_the_mode(&["cargo test", "npm run \"a b\""]),
            [
                "--allowedTools",
                "Bash(cargo test *)",
                "Bash(npm run \"a b\" *)",
                "--",
                "{prompt}"
            ]
        );
        assert_eq!(args_after_the_mode(&[]), ["--", "{prompt}"]);
    }

    #[test]
    fn the_sandbox_of_the_template_opens_what_it_is_given() {
        let sandbox = Sandbox {
            hosts: vec!["a.io".to_owned()],
            write: vec!["~/a".to_owned(), "/b \"c\"".to_owned()],
            localhost: true,
        };
        let root: toml::Table = ClaudeCode.template(&[], &sandbox).parse().unwrap();
        let agent = &root["agent"][0];
        assert_eq!(agent["sandbox"].as_bool(), Some(true));
        assert_eq!(agent["sandbox_hosts"], vec!["a.io"].into());
        assert_eq!(agent["sandbox_write"], vec!["~/a", "/b \"c\""].into());
        assert_eq!(agent["sandbox_localhost"].as_bool(), Some(true));
    }
}
