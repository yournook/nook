//! How Claude Code gets other repositories to read and is kept from changing them, see section
//! 1.12 of `docs/agent-behavior.md`.
//!
//! Rules in its settings allow it to read them, and deny it to edit them. With `--restricted`,
//! its tools for files see only its own directories whatever the rules say, so `--add-dir` makes
//! each repository one of them. That also lets the agent edit there, which the rules that deny it
//! take away again. Without `--restricted`, the option is not used, because Claude Code would
//! take skills from there.

use serde_json::{Map, Value};

use super::sandbox::{self, list_in, object_in};
use crate::{Reader, StartContext};

/// Keeps the file tools in the directories of the agent, and ignores the settings of a project.
const RESTRICTED: &str = "--restricted";

/// Has all directories behind it until the next option.
const ADD_DIR: &str = "--add-dir";

/// What means something else than itself in the path of a rule, or could end it.
const SPECIAL: [char; 9] = ['*', '?', '[', ']', '{', '}', '(', ')', '\\'];

/// Fails if no rule can name `dir`, because the rule would be about other files too, or about
/// none.
pub(super) fn check(dir: &str, _: &Reader<'_>) -> Result<(), String> {
    match dir
        .chars()
        .find(|char| SPECIAL.contains(char) || char.is_control())
    {
        None => Ok(()),
        Some(char) => Err(format!(
            "{dir} has the character {char:?}, which the rules of Claude Code cannot name"
        )),
    }
}

/// Lets the agent read what is in [`StartContext::reads`], which it otherwise asks for, and denies
/// it to edit that, whatever else allows it. If the sandbox is on, commands cannot write there
/// either.
pub(super) fn open(
    settings: &mut Map<String, Value>,
    context: &StartContext<'_>,
) -> Result<(), String> {
    if context.reads.is_empty() {
        return Ok(());
    }
    let permissions = object_in(settings, "permissions", "permissions")?;
    for (key, tool) in [("allow", "Read"), ("deny", "Edit")] {
        // With one `/`, a path starts at the directory of the settings.
        let rules = { context.reads.iter() }.map(|dir| format!("{tool}(/{dir}/**)").into());
        list_in(permissions, key, "permissions")?.extend(rules);
    }
    // By the `[[agent]]`, or by the user in the settings themselves.
    let is_sandboxed = { settings.get("sandbox") }
        .and_then(|sandbox| sandbox.get("enabled"))
        .is_some_and(|enabled| *enabled == true);
    if is_sandboxed {
        sandbox::close(settings, context.reads)?;
    }
    Ok(())
}

/// The arguments that make `reads` directories of an agent with the arguments `user`, if it sees
/// no others. An option has to follow them.
pub(super) fn arguments(user: &[String], reads: &[&str]) -> Vec<String> {
    let mut options = user.iter().take_while(|arg| *arg != "--");
    if reads.is_empty() || !options.any(|arg| arg == RESTRICTED) {
        return Vec::new();
    }
    let dirs = reads.iter().copied();
    [ADD_DIR]
        .into_iter()
        .chain(dirs)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use serde_json::{Value, json};

    use super::super::{ClaudeCode, sandbox};
    use crate::{Adapter as _, Arg, Conversation, Reader, Sandbox, Start, StartContext};

    /// The start of an agent with the settings `own` that can read `reads`. Its sandbox is on if
    /// there is a directory `bin` with the programs for it.
    fn started(own: &Value, reads: &[&str], bin: Option<&Path>) -> Result<Start, String> {
        started_with(&["--settings", &own.to_string()], reads, bin)
    }

    fn started_with(args: &[&str], reads: &[&str], bin: Option<&Path>) -> Result<Start, String> {
        let args: Vec<_> = args.iter().map(|&arg| arg.to_owned()).collect();
        let sandbox = Sandbox {
            write: vec!["/src".to_owned()],
            ..Sandbox::default()
        };
        let mut environment = BTreeMap::from([("HOME".into(), "/no-home/me".into())]);
        environment.extend(bin.map(|bin| ("PATH".into(), bin.into())));
        ClaudeCode.start(&StartContext {
            args: &args,
            sandbox: bin.map(|_| &sandbox),
            environment: &environment,
            temporary: None,
            worktree: "/w".as_ref(),
            reads,
            files: "/n/files".as_ref(),
            nook: "/nook".as_ref(),
            conversation: Conversation::New("new"),
            before_end: None,
        })
    }

    fn settings(start: &Start) -> Value {
        serde_json::from_str(&start.files[0].1).unwrap()
    }

    #[test]
    fn another_repository_can_be_read_and_not_edited_whatever_the_user_allows() {
        let own = json!({ "permissions": {
            "defaultMode": "acceptEdits",
            "allow": ["Edit"],
            "deny": ["Read(~/.ssh/**)"],
        } });
        let start = started(&own, &["/src/api", "/src/my web"], None).unwrap();
        let settings = settings(&start);
        assert_eq!(
            settings["permissions"],
            json!({
                "defaultMode": "acceptEdits",
                "allow": ["Edit", "Read(//src/api/**)", "Read(//src/my web/**)"],
                "deny": ["Read(~/.ssh/**)", "Edit(//src/api/**)", "Edit(//src/my web/**)"],
            })
        );
        assert_eq!(settings.get("sandbox"), None);
    }

    #[test]
    fn only_an_agent_that_is_kept_in_its_directories_gets_another_one() {
        let file = "/n/files/settings.json";
        let added = |args: &[&str], reads: &[&str]| {
            let start = started_with(args, reads, None).unwrap();
            let added = start.args.into_iter().filter_map(|arg| match arg {
                Arg::Nook(arg) => Some(arg),
                Arg::User(_) => None,
            });
            added.collect::<Vec<_>>()
        };
        let restricted = &["--print", "--restricted", "--", "{prompt}"];
        let reads = &["/src/api", "/src/my web"];
        let session = ["--session-id", "new"];
        // An option comes after the directories, or the next argument would be one of them.
        let dirs = ["--add-dir", "/src/api", "/src/my web", "--settings", file];
        assert_eq!(added(restricted, reads), [&dirs[..], &session].concat());

        let alone = [&["--settings", file][..], &session].concat();
        assert_eq!(added(restricted, &[]), alone);
        for args in [&["--print"][..], &["--print", "--", "--restricted"]] {
            assert_eq!(added(args, reads), alone, "{args:?}");
        }
    }

    #[test]
    fn an_agent_with_nothing_else_to_read_gets_no_permissions() {
        let start = started(&json!({}), &[], None).unwrap();
        assert_eq!(settings(&start).get("permissions"), None);
    }

    #[test]
    fn no_command_in_the_sandbox_writes_to_another_repository_in_an_open_directory() {
        let bin = std::env::temp_dir().join(format!("nook-claude-reads-{}", std::process::id()));
        fs::create_dir_all(&bin).unwrap();
        for (program, _) in sandbox::PROGRAMS {
            fs::write(bin.join(program), "").unwrap();
        }
        let own = json!({ "sandbox": { "filesystem": { "denyWrite": ["/mine"] } } });
        let start = started(&own, &["/src/api"], Some(&bin));
        fs::remove_dir_all(&bin).unwrap();

        let filesystem = &settings(&start.unwrap())["sandbox"]["filesystem"];
        assert_eq!(
            *filesystem,
            json!({ "allowWrite": ["/src"], "denyWrite": ["/mine", "/src/api"] })
        );
    }

    #[test]
    fn a_sandbox_of_the_user_is_closed_too_and_one_that_is_not_on_stays_as_it_is() {
        let filesystem = json!({ "allowWrite": ["/src"] });
        let on = json!({ "enabled": true, "filesystem": filesystem });
        let start = started(&json!({ "sandbox": on }), &["/src/api"], None).unwrap();
        assert_eq!(
            settings(&start)["sandbox"],
            json!({
                "enabled": true,
                "filesystem": { "allowWrite": ["/src"], "denyWrite": ["/src/api"] },
            })
        );
        for own in [
            json!({ "enabled": false, "filesystem": filesystem }),
            json!({ "filesystem": filesystem }),
        ] {
            let start = started(&json!({ "sandbox": own }), &["/src/api"], None).unwrap();
            assert_eq!(settings(&start)["sandbox"], own);
        }
    }

    #[test]
    fn settings_that_would_turn_the_rules_off_are_an_error() {
        for (own, reason) in [
            (json!([]), "`permissions` in its settings is not an object"),
            (
                json!({ "allow": "Read" }),
                "`permissions.allow` in its settings is not a list",
            ),
            (
                json!({ "deny": {} }),
                "`permissions.deny` in its settings is not a list",
            ),
        ] {
            let own = json!({ "permissions": own });
            let error = started(&own, &["/src/api"], None).unwrap_err();
            assert_eq!(error, reason);
        }
    }

    #[test]
    fn a_directory_whose_name_is_a_pattern_cannot_be_given() {
        let reader = Reader {
            args: &[],
            sandbox: None,
            environment: &BTreeMap::new(),
            temporary: None,
        };
        let check = |dir: &str| ClaudeCode.reads_others().unwrap()(dir, &reader);
        for dir in ["/src/my web", "/src/ä-b_c.d/e@f", "/src/a,b"] {
            check(dir).unwrap();
        }
        for char in ['*', '?', '[', ']', '{', '}', '(', ')', '\\', '\n'] {
            let error = check(&format!("/src/a{char}b")).unwrap_err();
            assert!(error.contains(&format!("{char:?}")), "{error}");
        }
    }
}
