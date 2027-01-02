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

fn variables(environment: &[(&str, &OsStr)]) -> BTreeMap<OsString, OsString> {
    let variables = environment.iter();
    variables
        .map(|&(name, value)| (name.into(), value.into()))
        .collect()
}

fn started_in(
    args: &[&str],
    environment: &[(&str, &OsStr)],
    dirs: [&OsStr; 3],
) -> Result<Start, String> {
    started_as(args, environment, None, dirs)
}

/// With `of_user`, the agent has an account that the user has added.
fn started_as(
    args: &[&str],
    environment: &[(&str, &OsStr)],
    of_user: Option<&[(&str, &OsStr)]>,
    dirs: [&OsStr; 3],
) -> Result<Start, String> {
    let [worktree, files, nook] = dirs.map(Path::new);
    OpenCode.start(&StartContext {
        args: &owned(args),
        sandbox: None,
        environment: &variables(environment),
        of_user: of_user.map(variables).as_ref(),
        temporary: None,
        worktree,
        files,
        nook,
        conversation: Conversation::New("new"),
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
    let [(name, plugin), (tokens, _)] = &start.files[..] else {
        panic!("not two files: {:?}", start.files);
    };
    assert_eq!([name, tokens], ["index.js", "tokens.jsonl"]);
    for line in [
        "const NOOK = \"/it's/nook\";",
        "const WORKTREE = \"/w \\\"1\\\"\";",
        "const TOKENS = \"/n/files/tokens.jsonl\";",
    ] {
        assert!(plugin.lines().any(|it| it == line), "{plugin}");
    }
    let advice = start.if_unheard.unwrap();
    assert!(advice.contains("`opencode --version` says 2"), "{advice}");
}

#[test]
fn commands_get_the_database_of_the_user_and_never_that_of_an_added_account() {
    let of_account = [("OPENCODE_DB", OsStr::new("/n/accounts/1/opencode.db"))];
    let [empty, own] = ["", "/my \"1\""].map(|value| [("OPENCODE_DB", OsStr::new(value))]);
    let broken = [("OPENCODE_DB", OsStr::from_bytes(b"/\xff"))];
    let started = |of_user| {
        let dirs = [OsStr::new("/a"); 3];
        started_as(&["--standalone"], &of_account, of_user, dirs)
    };
    for (of_user, database) in [
        // The variable is of the user then, so it stays.
        (None, "undefined"),
        (Some(&[][..]), "null"),
        // OpenCode does not start with an empty one.
        (Some(&empty[..]), "null"),
        (Some(&own[..]), r#""/my \"1\"""#),
    ] {
        let start = started(of_user).unwrap();
        let plugin = &start.files[0].1;
        let line = format!("const DATABASE = {database};");
        assert!(plugin.lines().any(|it| it == line), "{line}: {plugin}");
        assert!(!plugin.contains("/n/accounts"), "{plugin}");
    }
    assert!(started(Some(&broken)).is_err());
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
            "OPENCODE_CONFIG_CONTENT has `plugin`, the key of OpenCode 1: name your plugins in \
             `plugins` instead of `plugin`",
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
    assert!(agent.get("sandbox").is_none());
    // As one argument, because only what contains `{prompt}` is left out without a prompt.
    assert!(template.contains("\"--prompt={prompt}\""), "{template}");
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
