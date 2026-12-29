//! Claude Code of Anthropic. `docs/agent-behavior.md` describes how it behaves.
//!
//! It uses only the last `--settings`, so [`Adapter::start`] merges the settings that Nook
//! adds with those that the user has in `args`.

mod hook;
mod lead;
mod reads;
mod resume;
mod sandbox;
mod transcript;

use serde::Deserialize;
use serde_json::Value;

use crate::text::short_line;
use crate::usage::{NEAR, whole_percent};
use crate::{
    Adapter, AsLead, CheckRead, Hook, Limit, LimitKind, Login, ReachedLimit, Report, Resume,
    Sandbox, Start, StartContext, UsageQuery,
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
    file: None,
    default: None,
    sign_in: &["auth", "login"],
    sign_out: Some(&["auth", "logout"]),
    signing: &[],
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
    check_args: |_| Ok(()),
    check_version: None,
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

    fn lead(&self) -> Option<AsLead> {
        Some(lead::LEAD)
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
mod tests;
