//! `OpenCode` 2. Section 4 of `docs/agent-behavior.md` describes how it behaves, and what nobody
//! has tried with it.

mod hook;
mod login;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use serde_json::{Map, Value};

use crate::{Adapter, Hook, Login, Sandbox, Start, StartContext};

const TEMPLATE: &str = include_str!("opencode/template.toml");

const PLUGIN: &str = include_str!("opencode/plugin.js");

/// `OpenCode` loads a plugin only from a directory, in which it looks for this name.
const PLUGIN_FILE: &str = "index.js";

/// Settings as JSON, which `OpenCode` adds to those in the files of the user and the project.
const SETTINGS: &str = "OPENCODE_CONFIG_CONTENT";

/// Without it, an agent without a provider sends its prompt to a hosted model.
const NO_FREE_MODELS: &str = "OPENCODE_DISABLE_FREE_MODELS";

const IF_UNHEARD: &str = "OpenCode did not load the plugin of nook, or got no message: check \
                          that `opencode --version` says 2, and look for \"plugin\" in \
                          ~/.local/share/opencode/log/opencode.log";

#[derive(Debug)]
pub(crate) struct OpenCode;

impl Adapter for OpenCode {
    fn name(&self) -> &'static str {
        "opencode"
    }

    fn title(&self) -> &'static str {
        "OpenCode"
    }

    fn program(&self) -> &'static str {
        "opencode"
    }

    fn settings(&self) -> &'static str {
        ".config/opencode"
    }

    /// Only a file can allow single commands, so the template allows all of them and says so.
    fn template(&self, _: &[&str], _: &Sandbox) -> String {
        TEMPLATE.to_owned()
    }

    fn start(&self, context: &StartContext<'_>) -> Result<Start, String> {
        login::check_args(context.args)?;
        let plugin = PLUGIN
            .replace("{nook}", &quoted(context.nook)?)
            .replace("{worktree}", &quoted(context.worktree)?)
            .replace("{database}", &database(context)?);
        let mut env = BTreeMap::from([(SETTINGS.to_owned(), settings(context)?)]);
        if !context.environment.contains_key(OsStr::new(NO_FREE_MODELS)) {
            env.insert(NO_FREE_MODELS.to_owned(), "1".to_owned());
        }
        Ok(Start {
            env,
            files: vec![(PLUGIN_FILE.to_owned(), plugin)],
            if_unheard: Some(IF_UNHEARD.to_owned()),
            ..Start::unchanged(context.args)
        })
    }

    fn login(&self) -> Option<&'static Login> {
        Some(&login::LOGIN)
    }

    fn hook(&self) -> Option<Hook> {
        Some(hook::HOOK)
    }
}

fn text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("the path {} is not UTF-8", path.display()))
}

/// `path` as a string in JavaScript.
fn quoted(path: &Path) -> Result<String, String> {
    Ok(Value::from(text(path)?).to_string())
}

/// What the plugin does with the variable of the database for commands, in JavaScript.
fn database(context: &StartContext<'_>) -> Result<String, String> {
    let Some(of_user) = context.of_user else {
        return Ok("undefined".to_owned());
    };
    let own = of_user.get(OsStr::new(login::LOGIN.home));
    // An empty one is none, as where it decides about the account.
    match own.filter(|own| !own.is_empty()) {
        Some(own) => quoted(Path::new(own)),
        None => Ok("null".to_owned()),
    }
}

/// The settings that the user has in [`SETTINGS`], with the plugin of Nook after theirs. Those
/// in files stay as they are, because `OpenCode` adds the lists together.
fn settings(context: &StartContext<'_>) -> Result<String, String> {
    let mut settings = match context.environment.get(OsStr::new(SETTINGS)) {
        None => Map::new(),
        Some(own) => own
            .to_str()
            .and_then(|own| serde_json::from_str(own).ok())
            .ok_or_else(|| {
                format!("{SETTINGS} is not a JSON object, so nook cannot add its plugin to it")
            })?,
    };
    if settings.contains_key("plugin") {
        return Err(format!(
            "{SETTINGS} has `plugin`, the key of OpenCode 1, and nobody has tried it together \
             with that of OpenCode 2: use `plugins`"
        ));
    }
    let plugins = settings
        .entry("plugins")
        .or_insert_with(|| Value::Array(Vec::new()));
    let Value::Array(plugins) = plugins else {
        return Err(format!("`plugins` in {SETTINGS} is not a list"));
    };
    plugins.push(text(context.files)?.into());
    Ok(Value::Object(settings).to_string())
}

#[cfg(test)]
mod tests;
