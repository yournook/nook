//! Claude Code as the lead of a project or a group: the permissions of the person, and rules that always ask
//! before a decision that is theirs, see section 1.12 of `docs/agent-behavior.md`.

use serde_json::Value;

use super::hook::{FILE, SETTINGS, add_to_lead, read_settings};
use super::resume;
use super::sandbox::{list_in, object_in};
use crate::options::{WithValue, take};
use crate::{Arg, LeadContext, LeadStart};

const MODE: WithValue = WithValue {
    short: None,
    long: "--permission-mode",
};

/// The mode that says no where another one would ask. In all others, a rule of `ask` asks.
const NEVER_ASKS: &str = "dontAsk";

pub(super) fn start(context: &LeadContext<'_>) -> Result<LeadStart, String> {
    let mut user = context.args.to_vec();
    let mut settings = match take(&mut user, &SETTINGS)?.pop() {
        Some(own) => read_settings(&own, context.dir)?,
        None => serde_json::Map::new(),
    };
    add_to_lead(&mut settings, context.nook)?;
    let permissions = object_in(&mut settings, "permissions", "permissions")?;
    let rules = context.asks_before.iter();
    list_in(permissions, "ask", "permissions")?
        .extend(rules.map(|pattern| Value::from(format!("Bash({pattern})"))));
    let mode = take(&mut user.clone(), &MODE)?.pop();
    let mode = mode.or_else(|| Some(permissions.get("defaultMode")?.as_str()?.to_owned()));
    let mut options = user.iter().take_while(|&arg| arg != "--");
    let prints = options.any(|arg| ["-p", "--print"].contains(&arg.as_str()));
    let file = context.files.join(FILE);
    let file = file
        .to_str()
        .ok_or("the path of its settings is not UTF-8")?;
    let (conversation, session) = resume::arguments(context.conversation, &user)?;
    // It takes each value up to the next option, which is there in any case.
    let also = (!context.also.is_empty())
        .then_some("--add-dir")
        .into_iter();
    let also = also.chain(context.also.iter().map(String::as_str));
    let about = context.about.map(|about| ["--append-system-prompt", about]);
    let added = also.chain(about.into_iter().flatten());
    let added = added.chain([SETTINGS.long, file]).map(str::to_owned);
    let added = added.chain(conversation);
    Ok(LeadStart {
        args: { added.map(Arg::Nook) }
            .chain(user.into_iter().map(Arg::User))
            .collect(),
        files: vec![(FILE.to_owned(), Value::Object(settings).to_string())],
        session,
        asks: !prints && mode.as_deref() != Some(NEVER_ASKS),
    })
}

#[cfg(test)]
mod tests;
