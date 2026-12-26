//! `OpenCode` 2. Section 4 of `docs/agent-behavior.md` describes how it behaves, and what nobody
//! has tried with it.

mod hook;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use serde_json::{Map, Value};

use crate::{Adapter, Hook, Sandbox, Start, StartContext};

const TEMPLATE: &str = include_str!("opencode/template.toml");

const PLUGIN: &str = include_str!("opencode/plugin.js");

/// `OpenCode` loads a plugin only from a directory, in which it looks for this name.
const PLUGIN_FILE: &str = "index.js";

/// Runs the tools in a server that belongs to the process group of the agent.
const STANDALONE: &str = "--standalone";

/// Settings as JSON, which `OpenCode` adds to those in the files of the user and the project.
const SETTINGS: &str = "OPENCODE_CONFIG_CONTENT";

/// Without it, an agent without a provider sends its prompt to a hosted model.
const NO_FREE_MODELS: &str = "OPENCODE_DISABLE_FREE_MODELS";

const IF_UNHEARD: &str = "OpenCode did not load the plugin of Nook, or got no message: check \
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
        let mut options = context.args.iter().take_while(|&arg| arg != "--");
        if !options.any(|arg| arg == STANDALONE) {
            return Err(format!(
                "`{STANDALONE}` is missing in its args: without it, a server in the background \
                 can run its tools, where Nook can neither refuse nor stop them. Add \
                 \"{STANDALONE}\" to its args and its interactive_args"
            ));
        }
        let plugin = PLUGIN
            .replace("{nook}", &quoted(context.nook)?)
            .replace("{worktree}", &quoted(context.worktree)?);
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

/// The settings that the user has in [`SETTINGS`], with the plugin of Nook after theirs. Those
/// in files stay as they are, because `OpenCode` adds the lists together.
fn settings(context: &StartContext<'_>) -> Result<String, String> {
    let mut settings = match context.environment.get(OsStr::new(SETTINGS)) {
        None => Map::new(),
        Some(own) => own
            .to_str()
            .and_then(|own| serde_json::from_str(own).ok())
            .ok_or_else(|| {
                format!("{SETTINGS} is not a JSON object, so Nook cannot add its plugin to it")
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
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;

    use serde_json::{Value, json};

    use super::OpenCode;
    use crate::{Adapter as _, Arg, Conversation, Sandbox, Start, StartContext};

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|&arg| arg.to_owned()).collect()
    }

    fn started_in(
        args: &[&str],
        environment: &[(&str, &OsStr)],
        dirs: [&OsStr; 3],
    ) -> Result<Start, String> {
        let environment: BTreeMap<OsString, OsString> = environment
            .iter()
            .map(|&(name, value)| (name.into(), value.into()))
            .collect();
        let [worktree, files, nook] = dirs.map(Path::new);
        OpenCode.start(&StartContext {
            args: &owned(args),
            sandbox: None,
            environment: &environment,
            temporary: None,
            worktree,
            reads: &[],
            files,
            nook,
            conversation: Conversation::New("new"),
            before_end: None,
        })
    }

    fn started(args: &[&str], environment: &[(&str, &str)]) -> Result<Start, String> {
        let environment: Vec<_> = { environment.iter() }
            .map(|&(name, value)| (name, OsStr::new(value)))
            .collect();
        let dirs = ["/w \"1\"", "/n/files", "/it's/nook"].map(OsStr::new);
        started_in(args, &environment, dirs)
    }

    fn settings(start: &Start) -> Value {
        serde_json::from_str(&start.env["OPENCODE_CONFIG_CONTENT"]).unwrap()
    }

    #[test]
    fn it_does_not_start_if_a_server_in_the_background_could_run_its_tools() {
        for args in [
            &["run", "--", "{prompt}"][..],
            &[],
            // This one is a part of the prompt.
            &["run", "--", "--standalone"],
            &["run", "--server", "http://localhost:1", "--", "{prompt}"],
        ] {
            let error = started(args, &[]).unwrap_err();
            assert!(
                error.starts_with("`--standalone` is missing in its args: "),
                "{args:?}: {error}"
            );
        }
        for args in [
            &["run", "--standalone", "--", "{prompt}"][..],
            &["--standalone"],
        ] {
            let users: Vec<_> = owned(args).into_iter().map(Arg::User).collect();
            assert_eq!(started(args, &[]).unwrap().args, users);
        }
    }

    #[test]
    fn the_run_gets_a_plugin_that_knows_nook_and_the_worktree_and_no_permission() {
        let start = started(&["--standalone"], &[]).unwrap();

        assert_eq!(settings(&start), json!({ "plugins": ["/n/files"] }));
        assert_eq!(start.env["OPENCODE_DISABLE_FREE_MODELS"], "1");
        assert_eq!(start.env.len(), 2);
        let [(name, plugin)] = &start.files[..] else {
            panic!("not one file: {:?}", start.files);
        };
        assert_eq!(name, "index.js");
        for line in [
            "const NOOK = \"/it's/nook\";",
            "const WORKTREE = \"/w \\\"1\\\"\";",
        ] {
            assert!(plugin.lines().any(|it| it == line), "{plugin}");
        }
        let advice = start.if_unheard.unwrap();
        assert!(advice.contains("`opencode --version` says 2"), "{advice}");
    }

    #[test]
    fn the_settings_of_the_user_in_the_environment_stay() {
        let own = r#"{"model":"a/b","plugins":["-*","/own"]}"#;
        let start = started(
            &["--standalone"],
            &[
                ("OPENCODE_CONFIG_CONTENT", own),
                ("OPENCODE_DISABLE_FREE_MODELS", "0"),
            ],
        );
        let start = start.unwrap();
        assert_eq!(
            settings(&start),
            json!({ "model": "a/b", "plugins": ["-*", "/own", "/n/files"] })
        );
        assert_eq!(start.env.len(), 1);
    }

    #[test]
    fn settings_that_cannot_take_the_plugin_are_an_error() {
        for (own, reason) in [
            ("", "OPENCODE_CONFIG_CONTENT is not a JSON object"),
            ("[]", "OPENCODE_CONFIG_CONTENT is not a JSON object"),
            (r#"{"plugins":"/own"}"#, "`plugins` in OPENCODE_CONFIG"),
            (
                r#"{"plugin":["/own"]}"#,
                "OPENCODE_CONFIG_CONTENT has `plugin`",
            ),
        ] {
            let error = started(&["--standalone"], &[("OPENCODE_CONFIG_CONTENT", own)]);
            let error = error.unwrap_err();
            assert!(error.starts_with(reason), "{own}: {error}");
        }
        let broken = OsStr::from_bytes(b"/\xff");
        let variable = [("OPENCODE_CONFIG_CONTENT", broken)];
        assert!(started_in(&["--standalone"], &variable, [OsStr::new("/"); 3]).is_err());
        for at in 0..3 {
            let mut dirs = [OsStr::new("/a"); 3];
            dirs[at] = broken;
            let error = started_in(&["--standalone"], &[], dirs).unwrap_err();
            assert!(error.ends_with("is not UTF-8"), "{error}");
        }
    }

    #[test]
    fn the_template_can_start_and_only_what_works_alone_allows_everything() {
        let template = OpenCode.template(&["cargo test"], &Sandbox::default());
        let root: toml::Table = template.parse().unwrap();
        let agent = &root["agent"][0];
        assert_eq!(agent["kind"].as_str(), Some(OpenCode.name()));
        assert_eq!(agent["command"].as_str(), Some(OpenCode.program()));
        // It would be an error.
        assert!(agent.get("sandbox").is_none());
        for (key, expected) in [
            (
                "args",
                &["run", "--standalone", "--auto", "--", "{prompt}"][..],
            ),
            ("interactive_args", &["--standalone"]),
        ] {
            let args = agent[key].as_array().unwrap().iter();
            let args: Vec<_> = args.map(|arg| arg.as_str().unwrap()).collect();
            assert_eq!(args, expected, "{key}");
            assert!(started(&args, &[]).is_ok());
        }
    }
}
