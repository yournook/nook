//! What is different for Codex as a lead, see section 2.10 of `docs/agent-behavior.md`.
//!
//! Codex has no option that names its tools. So what keeps a lead from writing is the sandbox, which is
//! always `read-only`, and that nobody is asked whether a command may leave it. The person can have rules
//! that let some commands leave it, as the settings of Claude Code can. Nook has no way to turn those off.

use super::args::{CONFIG, NO_DAEMON, SANDBOX, config};
use super::hook::quoted;
use super::resume::PROMPT;
use super::sandbox::{ADD_DIR, PROXY, READS};
use crate::operation::{ADD_TASK, DIR, DRAFT_PLAN, LEAD_TOOLS, SECRET};
use crate::options::WithValue;
use crate::{AsLead, Conversation, Sandbox, StartContext};

pub(super) const LEAD: AsLead = AsLead {
    settle,
    check_version: Some(check_version),
};

/// The oldest version that can be a lead. How a conversation of an older one goes on is not known.
const OLDEST: [u32; 3] = [0, 180, 0];

/// What an option of the user with a value means for a lead.
#[derive(Debug, Clone, Copy)]
enum Meaning {
    /// It opens nothing.
    Kept,
    /// It opens something, or Nook decides that for a lead.
    TakenOut,
    /// Its value is a `key=value` of the configuration.
    Setting,
    /// Its value is the name of a feature.
    Feature,
}

/// The option that says when Codex asks whether a command may leave the sandbox.
const APPROVAL: &str = "--ask-for-approval";

/// How many seconds Codex waits for the tool that makes a task. That waits while Nook has something to do
/// with the lead, such as an update of a large copy. If Codex gave up before, the lead would ask for the
/// same task again.
const TOOL_TIMEOUT: u32 = 3600;

/// The feature without which no hook runs.
const HOOKS: &str = "hooks";

/// The options with a value.
const WITH_VALUE: [(WithValue, Meaning); 9] = [
    (CONFIG, Meaning::Setting),
    (SANDBOX, Meaning::TakenOut),
    (option(None, "--enable"), Meaning::Feature),
    (option(None, "--disable"), Meaning::Feature),
    (option(None, "--local-provider"), Meaning::Kept),
    (option(None, ADD_DIR), Meaning::TakenOut),
    (option(Some("-m"), "--model"), Meaning::Kept),
    (option(Some("-a"), APPROVAL), Meaning::TakenOut),
    // It would leave the copy.
    (option(Some("-C"), "--cd"), Meaning::TakenOut),
];

/// The options without a value that open nothing.
const KEPT: [&str; 4] = [NO_DAEMON, "--no-alt-screen", "--oss", "--search"];

/// Those that a lead does not get. With the last one, the hooks of a repository would run outside of
/// the sandbox without a question.
const TAKEN_OUT: [&str; 3] = [
    "--dangerously-bypass-approvals-and-sandbox",
    "--yolo",
    "--dangerously-bypass-hook-trust",
];

/// The keys about which Nook decides for a lead, each with everything below it.
const DECIDED: [&str; 8] = [
    "approval_policy",
    "default_permissions",
    "features.hooks",
    "features.network_proxy",
    "memories",
    "permissions",
    "sandbox_mode",
    "sandbox_workspace_write",
];

/// The keys that open nothing, each with everything below it. A person can have MCP servers of their own
/// in their settings too.
const HARMLESS: [&str; 9] = [
    "developer_instructions",
    "mcp_servers",
    "model",
    "model_provider",
    "model_providers",
    "model_reasoning_effort",
    "model_reasoning_summary",
    "model_verbosity",
    "tui",
];

/// The key above that counts only with something below it. All of it would have the server of Nook too.
const SERVERS: &str = "mcp_servers";

/// The trust of hooks. Codex refuses to start with a key below it, and Nook would not see that.
const TRUST: &str = "hooks.state";

const fn option(short: Option<&'static str>, long: &'static str) -> WithValue {
    WithValue { short, long }
}

/// The arguments of a lead: its sandbox, and what of `args` opens nothing. A person says everything on
/// the terminal, so no word is left that could be a first message or a command of Codex.
///
/// Its sandbox reaches no host. Nobody has tried how Codex opens one and still writes nowhere.
fn settle(args: &[String], _: &Sandbox) -> Result<(Vec<String>, Sandbox), String> {
    let mut settled = vec![SANDBOX.long.to_owned(), READS.to_owned()];
    let mut rest = args.iter().cloned();
    'args: while let Some(arg) = rest.next() {
        if arg == "--" {
            break;
        }
        for (option, meaning) in &WITH_VALUE {
            let Some(value) = option.value(&arg, &mut rest)? else {
                continue;
            };
            // What has the prompt in it is left out, as in every conversation without one.
            if is_kept(option.long, *meaning, &value)? && !value.contains(PROMPT) {
                settled.extend([option.long.to_owned(), value]);
            }
            continue 'args;
        }
        if KEPT.contains(&arg.as_str()) {
            settled.push(arg);
        } else if !TAKEN_OUT.contains(&arg.as_str()) && !arg.contains(PROMPT) {
            return Err(unclear(&arg));
        }
    }
    match rest.find(|word| !word.contains(PROMPT)) {
        Some(word) => Err(unclear(&word)),
        None => Ok((settled, Sandbox::default())),
    }
}

/// Whether a lead gets the `option` with this `meaning` and this `value`.
fn is_kept(option: &str, meaning: Meaning, value: &str) -> Result<bool, String> {
    let key = match meaning {
        Meaning::Kept => return Ok(true),
        Meaning::TakenOut => return Ok(false),
        Meaning::Feature if [HOOKS, PROXY].contains(&value) => return Ok(false),
        Meaning::Feature => return Err(unclear(&format!("{option} {value}"))),
        Meaning::Setting => value.split_once('=').map_or(value, |(key, _)| key).trim(),
    };
    let is_in = |outer: &str| {
        { key.strip_prefix(outer) }.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    if DECIDED.into_iter().any(is_in) {
        Ok(false)
    } else if key == TRUST || (key != SERVERS && HARMLESS.into_iter().any(is_in)) {
        Ok(true)
    } else {
        Err(unclear(&format!("{option} {key}")))
    }
}

fn unclear(arg: &str) -> String {
    format!(
        "`{arg}` is in the interactive_args of its [[agent]], and Nook does not know what that opens \
         for a lead: take it out, or put an [[agent]] without it in front of this one"
    )
}

/// The arguments that only a lead gets: the server with the tools for tasks and plans, and that Codex runs
/// hooks, neither uses nor writes memories, and does not ask whether a command may leave the sandbox, as
/// the arguments of the sandbox say too.
///
/// The server has a random ID in its name, that of the conversation or of this start. So no settings
/// can have a server of that name, whose tool would be allowed here too. The names of the variables that
/// prove which lead asks are here, and not their values, because everybody can list the arguments.
pub(super) fn settings(context: &StartContext<'_>) -> Result<Vec<String>, String> {
    let (Conversation::New(id) | Conversation::Resumed(id)) = context.conversation;
    let nook = { context.nook.to_str() }.ok_or("the path of nook is not UTF-8")?;
    let [nook, arg, secret, dir] = [nook, LEAD_TOOLS, SECRET, DIR].map(quoted);
    let tools = [ADD_TASK, DRAFT_PLAN].map(|tool| format!("{tool}={{approval_mode=\"approve\"}}"));
    let tools = tools.join(",");
    let server = format!(
        "{{command={nook},args=[{arg}],env_vars=[{secret},{dir}],tool_timeout_sec={TOOL_TIMEOUT},\
         tools={{{tools}}}}}"
    );
    let mut settings = config(
        &format!("mcp_servers.nook_{}", id.replace('-', "")),
        &server,
    )
    .to_vec();
    for key in ["memories.use_memories", "memories.generate_memories"] {
        settings.extend(config(key, "false"));
    }
    settings.extend(config(&format!("features.{HOOKS}"), "true"));
    settings.extend([APPROVAL, "never"].map(str::to_owned));
    Ok(settings)
}

/// Codex prints `codex-cli 0.180.0`. A script in front of it can print the version of something else.
fn check_version(printed: &[u8]) -> Result<(), String> {
    let printed = String::from_utf8_lossy(printed);
    let mut words = printed.split_whitespace();
    let version = words.find(|word| *word == "codex-cli");
    let version = version.and_then(|_| words.next()).and_then(|word| {
        // What follows a `-` names a preview, which comes before the version itself.
        let (number, preview) = word.split_once('-').unwrap_or((word, ""));
        let parts: Result<Vec<u32>, _> = number.split('.').map(str::parse).collect();
        let parts: [u32; 3] = parts.ok()?.try_into().ok()?;
        Some((word, (parts, preview.is_empty())))
    });
    let is = match version {
        Some((_, version)) if version >= (OLDEST, true) => return Ok(()),
        Some((word, _)) => format!("this is {word}"),
        None => "this one does not say its version".to_owned(),
    };
    let [major, minor, patch] = OLDEST;
    Err(format!(
        "only Codex {major}.{minor}.{patch} or a later version can be the lead, and {is}"
    ))
}

#[cfg(test)]
mod tests;
