//! These protect `docs/lead.md#a-lead-with-codex`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::{check_version, settle};
use crate::codex::Codex;
use crate::{
    Adapter as _, Arg, Conversation, Message, Operation, Said, Sandbox, Start, StartContext, Told,
};

const ID: &str = "0c5f1a52-3f7e-4d6a-9b1e-2a4c6e8f0a1b";
const SERVER: &str = "nook_0c5f1a523f7e4d6a9b1e2a4c6e8f0a1b";

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|&arg| arg.to_owned()).collect()
}

/// A home and a copy. On Linux, `bwrap` is there.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("nook-codex-{name}-{}", std::process::id()));
        for dir in ["bin", "home/.codex", "copy/.codex"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("bin/bwrap"), "").unwrap();
        Self(root)
    }

    fn config(&self) -> PathBuf {
        self.0.join("home/.codex/config.toml")
    }

    /// The start of an agent whose `[[agent]]` has these arguments.
    fn started(
        &self,
        args: &[&str],
        conversation: Conversation<'_>,
        is_lead: bool,
    ) -> Result<Start, String> {
        let args = if is_lead {
            settle(&owned(args), &Sandbox::default())?.0
        } else {
            owned(args)
        };
        let environment: BTreeMap<OsString, OsString> = BTreeMap::from([
            ("HOME".into(), self.0.join("home").into()),
            ("PATH".into(), self.0.join("bin").into()),
        ]);
        Codex.start(&StartContext {
            args: &args,
            sandbox: Some(&Sandbox::default()),
            environment: &environment,
            of_user: None,
            temporary: None,
            worktree: &self.0.join("copy"),
            reads: &[],
            files: "/n/files".as_ref(),
            nook: "/nook".as_ref(),
            conversation,
            // Also for a task whose project has gates that run beside the agent.
            before_end: Some(Duration::from_secs(60)),
            is_lead,
        })
    }

    fn lead(&self, args: &[&str]) -> Start {
        self.started(args, Conversation::New(ID), true).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// All arguments, whoever they are from.
fn words(start: &Start) -> Vec<&str> {
    let words = start.args.iter().map(|arg| match arg {
        Arg::Nook(arg) | Arg::User(arg) => arg.as_str(),
    });
    words.collect()
}

/// The settings for this run, as one table. Each value has to be TOML.
fn settings(start: &Start) -> toml::Table {
    let words = words(start);
    let overrides = words.windows(2).filter(|pair| pair[0] == "-c");
    let lines: Vec<_> = overrides.map(|pair| pair[1]).collect();
    lines.join("\n").parse().unwrap()
}

const TASKS: [&str; 4] = ["--sandbox", "workspace-write", "--", "{prompt}"];

#[test]
fn what_a_person_opens_for_tasks_is_closed_for_a_lead() {
    for (args, kept) in [
        (&TASKS[..], &[][..]),
        (&[], &[]),
        (&["-s", "danger-full-access", "{prompt}"], &[]),
        (&["--yolo"], &[]),
        (&["--dangerously-bypass-approvals-and-sandbox"], &[]),
        (&["--dangerously-bypass-hook-trust"], &[]),
        (&["--add-dir", "/x", "--add-dir=/y"], &[]),
        (&["-a", "on-request", "--ask-for-approval=never"], &[]),
        (&["-C", "/clone", "--cd=/clone"], &[]),
        (&["-c", "sandbox_mode=\"workspace-write\""], &[]),
        (&["-c", "approval_policy=\"on-request\""], &[]),
        (&["-c", "default_permissions=\"mine\""], &[]),
        (&["-c", "permissions.mine.extends=\":workspace\""], &[]),
        (&["-c", "sandbox_workspace_write={}"], &[]),
        (&["-c", "sandbox_workspace_write.network_access=true"], &[]),
        (&["-c", "memories.use_memories=true"], &[]),
        (&["-c", "features.network_proxy=true"], &[]),
        (&["--enable", "network_proxy"], &[]),
        (&["--disable=network_proxy"], &[]),
        // Without its hooks, nothing would be refused and no end of a turn known.
        (&["--disable", "hooks"], &[]),
        (&["-c", "features.hooks=false"], &[]),
        // What has the prompt in it, as in every conversation without one.
        (&["-c", "developer_instructions=\"{prompt}\""], &[]),
        // What opens nothing stays.
        (&["-m", "x"], &["--model", "x"]),
        (&["--model=x", "--search"], &["--model", "x", "--search"]),
        (
            &["--oss", "--local-provider", "y"],
            &["--oss", "--local-provider", "y"],
        ),
        (
            &["--no-daemon", "--no-alt-screen"],
            &["--no-daemon", "--no-alt-screen"],
        ),
        (&["-c", "model=\"x\""], &["--config", "model=\"x\""]),
        (
            &["-cmcp_servers.mine.url=\"u\""],
            &["--config", "mcp_servers.mine.url=\"u\""],
        ),
    ] {
        let (settled, sandbox) = settle(&owned(args), &Sandbox::default()).unwrap();
        assert_eq!(settled[..2], ["--sandbox", "read-only"], "{args:?}");
        assert_eq!(settled[2..], *kept, "{args:?}");
        assert_eq!(sandbox, Sandbox::default());
        // It is the same for what is settled already.
        assert_eq!(
            settle(&settled, &sandbox),
            Ok((settled, sandbox)),
            "{args:?}"
        );
    }
}

#[test]
fn what_the_sandbox_of_an_agent_opens_stays_closed_for_a_lead() {
    let open = Sandbox {
        hosts: owned(&["crates.io"]),
        write: owned(&["/cache"]),
        localhost: true,
    };
    let (_, sandbox) = settle(&[], &open).unwrap();
    assert_eq!(sandbox, Sandbox::default());
}

#[test]
fn what_nook_does_not_know_is_refused() {
    for (args, named) in [
        (&["--new-option"][..], "--new-option"),
        (&["--profile", "x"], "--profile"),
        (&["-p", "x"], "-p"),
        (&["--search=x"], "--search=x"),
        // A command of Codex, or a first message that no person has sent.
        (&["exec"], "exec"),
        (&["resume", "--last"], "resume"),
        (&["--", "Hello"], "Hello"),
        (&["--", "{prompt}", "Hello"], "Hello"),
        // It can bring a tool, or be a part of the sandbox.
        (&["--enable", "new"], "--enable new"),
        (&["--disable=new"], "--disable new"),
        (&["-c", "features.new=true"], "--config features.new"),
        (&["-c", "new_key=1"], "--config new_key"),
        // They only begin like one that Nook knows.
        (&["-c", "memories_of=1"], "--config memories_of"),
        (&["-c", "models=1"], "--config models"),
        // Codex could ask then whether a command may leave the sandbox.
        (
            &["-c", "profiles.a.approval_policy=\"on-request\""],
            "--config profiles.a.approval_policy",
        ),
        // What is in such a table is not looked at.
        (&["-c", "features={a=true}"], "--config features"),
        (&["-c", "mcp_servers={}"], "--config mcp_servers"),
        (&["-c", "hooks.state.a={}"], "--config hooks.state.a"),
        (&["-c", " profile = \"x\""], "--config profile"),
    ] {
        let why = settle(&owned(args), &Sandbox::default()).unwrap_err();
        assert!(why.starts_with(&format!("`{named}` is in the ")), "{why}");
    }
    for option in ["-c", "--enable", "-m"] {
        let why = settle(&owned(&[option]), &Sandbox::default()).unwrap_err();
        assert_eq!(why, format!("{option} in its args has no value"));
    }
}

#[test]
fn a_lead_starts_read_only_asks_for_nothing_and_keeps_no_memories() {
    let fixture = Fixture::new("start");
    let start = fixture.lead(&["--sandbox", "workspace-write", "-m", "x", "--", "{prompt}"]);
    let words = words(&start);
    let sandbox = words.iter().position(|word| *word == "--sandbox").unwrap();
    assert_eq!(words[sandbox + 1], "read-only");
    assert_eq!(words.iter().filter(|word| **word == "--sandbox").count(), 1);
    assert!(words.contains(&"--no-daemon"), "{words:?}");
    assert_eq!(words[words.len() - 2..], ["--model", "x"]);
    let settings = settings(&start);
    assert_eq!(settings["approval_policy"].as_str(), Some("never"));
    let memories = json!({ "use_memories": false, "generate_memories": false });
    assert_eq!(json!(settings["memories"]), memories);
    // The settings of the person can turn them off, and a profile there can have Codex ask.
    assert_eq!(settings["features"]["hooks"].as_bool(), Some(true));
    let never = ["--ask-for-approval", "never"];
    assert!(words.windows(2).any(|it| it == never), "{words:?}");
    assert_eq!((start.session, start.printed.is_none()), (None, true));

    let of_task = fixture
        .started(&TASKS, Conversation::New(ID), false)
        .unwrap();
    let of_task = settings_text(&of_task);
    assert!(!of_task.contains("memories") && !of_task.contains("mcp_servers"));
}

fn settings_text(start: &Start) -> String {
    settings(start).to_string()
}

#[test]
fn the_server_for_tasks_is_allowed_by_a_name_that_nobody_knows_and_shows_no_secret() {
    let fixture = Fixture::new("server");
    for conversation in [Conversation::New(ID), Conversation::Resumed(ID)] {
        let start = fixture.started(&TASKS, conversation, true).unwrap();
        assert_eq!(
            json!(settings(&start)["mcp_servers"]),
            json!({ SERVER: {
                "command": "/nook",
                "args": ["lead-tools"],
                "env_vars": ["NOOK_HOOK_SECRET", "NOOK_HOOK_DIR"],
                "tool_timeout_sec": 3600,
                "tools": {
                    "add_task": { "approval_mode": "approve" },
                    "draft_plan": { "approval_mode": "approve" },
                    "read_issues": { "approval_mode": "approve" },
                    "suggest_tasks": { "approval_mode": "approve" },
                    "read_stopped_tasks": { "approval_mode": "approve" },
                    "take_small_step": { "approval_mode": "approve" },
                },
            } })
        );
        assert!(start.env.is_empty(), "{:?}", start.env);
    }
    let tool = format!("mcp__{SERVER}__read_stopped_tasks");
    assert!(tool.len() <= 64, "a model takes no longer name");
}

#[test]
fn a_lead_goes_on_with_its_id_behind_all_options() {
    let fixture = Fixture::new("resume");
    let start = |id| fixture.started(&["-m", "x"], Conversation::Resumed(id), true);
    let resumed = start(ID).unwrap();
    let words = words(&resumed);
    assert_eq!(words[words.len() - 4..], ["--model", "x", "resume", ID]);
    assert_eq!(resumed.session.as_deref(), Some(ID));
    // Codex would take it for a name, and begin a new conversation without a word.
    let why = start("the-last-one").unwrap_err();
    assert!(why.contains("is not one of Codex"), "{why}");
}

const COMMAND: &str = "'/nook' hook codex";

/// Those that a lead has, each with its time limit.
fn expected_hooks() -> Value {
    let hook = |more: Value| {
        let mut hook = json!({ "type": "command", "command": COMMAND, "timeout": 10 });
        for (key, value) in more.as_object().unwrap() {
            hook[key] = value.clone();
        }
        json!([{ "hooks": [hook] }])
    };
    let prompt = "'/nook' hook codex --at-prompt --limit-ms 60000 || echo 'Nook did not answer, so \
                  the copy of the repository that you read may be old. Tell the person.'";
    let end = "'/nook' hook codex --at-end --limit-ms 60000 || exit 1";
    json!({
        "PreToolUse": hook(json!({ "onFailure": "block" })),
        "SessionStart": hook(json!({})),
        "UserPromptSubmit": hook(json!({
            "command": prompt, "timeout": 65, "additionalContextLimit": 20000,
        })),
        "Interrupt": hook(json!({ "timeout": 3 })),
        "Stop": hook(json!({ "command": end, "timeout": 65 })),
    })
}

#[test]
fn a_lead_tells_of_each_message_and_of_the_end_of_a_turn_and_a_task_does_not() {
    let fixture = Fixture::new("hooks");
    let expected = expected_hooks();
    assert_eq!(json!(settings(&fixture.lead(&TASKS))["hooks"]), expected);

    // A person who has trusted these for one is not asked again for the other.
    let of_task = fixture
        .started(&TASKS, Conversation::New(ID), false)
        .unwrap();
    let both = ["PreToolUse", "SessionStart"].map(|name| (name.to_owned(), expected[name].clone()));
    assert_eq!(json!(settings(&of_task)["hooks"]), Value::from_iter(both));
}

/// Section 2.2 of `docs/agent-behavior.md` says what the hash is of.
#[test]
fn the_trust_of_each_hook_of_a_lead_is_in_the_lines_for_the_person() {
    let start = Fixture::new("trust").lead(&TASKS);
    let [(name, text)] = start.files.as_slice() else {
        panic!("not one file: {:?}", start.files);
    };
    assert_eq!(name, "trust.toml");
    assert!(text.contains("# For a lead, they also run it with each message"));
    let lines: toml::Table = text.parse().unwrap();
    let state = lines["hooks"]["state"].as_table().unwrap();
    let keys = [
        ("PreToolUse", "pre_tool_use"),
        ("SessionStart", "session_start"),
        ("UserPromptSubmit", "user_prompt_submit"),
        ("Interrupt", "interrupt"),
        ("Stop", "stop"),
    ];
    assert_eq!(state.len(), keys.len());
    let expected = expected_hooks();
    for (event, key) in keys {
        let mut hook = expected[event][0]["hooks"][0].clone();
        hook["async"] = false.into();
        // The keys are sorted, because a `Value` sorts them.
        let form = json!({ "event_name": key, "hooks": [hook] }).to_string();
        let hash = format!("sha256:{:x}", Sha256::digest(form));
        let of = &state[&format!("/<session-flags>/config.toml:{key}:0:0")];
        assert_eq!(of["trusted_hash"].as_str(), Some(&*hash), "{event}");
    }
}

#[test]
fn a_person_learns_at_the_start_that_the_hooks_are_not_all_trusted() {
    let fixture = Fixture::new("not-trusted");
    let says = |args: &[&str]| fixture.lead(args).doubt;
    let config = fixture.config();
    let why = says(&TASKS).unwrap();
    assert!(why.starts_with("Codex did not trust all hooks of Nook for a lead when it started: "));
    let advice = format!(
        "the lines of /n/files/trust.toml into {}, in place of those with the same names",
        config.display()
    );
    assert!(why.contains(&advice), "{why}");

    // Those of the tasks are not enough. Without the one for messages, the lead would seem to work.
    let of_task = fixture
        .started(&TASKS, Conversation::New(ID), false)
        .unwrap();
    assert_eq!(of_task.doubt, None, "the task needs a look then");
    assert!(!of_task.files[0].1.contains("For a lead"));
    fs::write(&config, &of_task.files[0].1).unwrap();
    assert!(says(&TASKS).is_some());

    let of_lead = fixture.lead(&TASKS).files[0].1.clone();
    fs::write(&config, &of_lead).unwrap();
    assert_eq!(says(&TASKS), None);
    // An entry can also only turn a hook off.
    fs::write(&config, of_lead.replace("trusted_hash", "other")).unwrap();
    assert!(says(&TASKS).is_some());
    // Codex skips a hook that is not as it was when the person trusted it.
    fs::write(&config, of_lead.replacen("sha256:", "sha256:0", 1)).unwrap();
    assert!(says(&TASKS).is_some());

    let turned = |to: &str| {
        let with = format!("enabled = {to}\ntrusted_hash");
        of_lead.replacen("trusted_hash", &with, 1)
    };
    fs::write(&config, turned("true")).unwrap();
    assert_eq!(says(&TASKS), None);
    fs::write(&config, turned("false")).unwrap();
    assert!(says(&TASKS).is_some());

    // The arguments can have the trust as well, and come before the settings.
    let lines: toml::Table = of_lead.parse().unwrap();
    let state = lines["hooks"]["state"].as_table().unwrap().iter();
    let state =
        state.map(|(key, trust)| format!("\"{key}\"={{trusted_hash={}}}", trust["trusted_hash"]));
    let state: Vec<_> = state.collect();
    let all = format!("hooks.state={{{}}}", state.join(","));
    let some = format!("hooks.state={{{}}}", state[..2].join(","));
    assert_eq!(says(&["-c", &all]), None);
    fs::write(&config, &of_lead).unwrap();
    assert!(says(&["-c", &some]).is_some());
    assert_eq!(
        says(&["-c", &some, "-c", &all]),
        None,
        "the last one counts"
    );
    let error = fixture.started(&["-c", "hooks.state={"], Conversation::New(ID), true);
    assert!(
        error
            .unwrap_err()
            .contains("`hooks.state` in its args is not TOML")
    );

    fs::write(&config, "x").unwrap();
    let error = fixture.started(&TASKS, Conversation::New(ID), true);
    assert!(error.unwrap_err().contains("are not TOML: "));
}

#[test]
fn a_profile_that_chooses_another_sandbox_keeps_a_lead_from_starting() {
    let fixture = Fixture::new("profile");
    let started = |is_lead| fixture.started(&TASKS, Conversation::New(ID), is_lead);
    let chooses = "default_permissions = \"mine\"\n";
    for file in ["home/.codex/config.toml", "copy/.codex/config.toml"] {
        let path = fixture.0.join(file);
        for (text, of_task) in [
            (chooses.to_owned(), false),
            (format!("[profiles.a]\n[profiles.b]\n{chooses}"), true),
        ] {
            fs::write(&path, text).unwrap();
            let why = started(true).unwrap_err();
            assert!(why.starts_with("`default_permissions` in "), "{why}");
            assert!(why.ends_with("which one counts: take it out"), "{why}");
            assert_eq!(started(false).is_ok(), of_task, "{file}");
        }
        fs::write(&path, "[profiles.a]\nmodel = \"x\"\n").unwrap();
        assert!(started(true).is_ok());
        fs::remove_file(&path).unwrap();
    }
}

fn hears(event: &str, agent: Option<&str>) -> Message {
    let input = json!({
        "session_id": ID, "transcript_path": "/t/s.jsonl", "cwd": "/copy",
        "hook_event_name": event, "agent_id": agent, "prompt": "hello",
        "last_assistant_message": "done", "stop_hook_active": false,
    });
    (Codex.hook().unwrap().read)(input.to_string().as_bytes()).unwrap()
}

#[test]
fn a_turn_begins_and_ends_with_the_lead_itself_and_not_with_an_agent_of_it() {
    let notice = Said::Notifies {
        needs_answer: false,
    };
    for (event, said) in [
        ("UserPromptSubmit", Said::Prompted),
        ("Stop", Said::Ends { last_message: None }),
        ("Interrupt", Said::Interrupted),
    ] {
        let of_lead = hears(event, None);
        let text = (said == Said::Prompted).then_some("hello");
        assert_eq!(of_lead.text.as_deref(), text);
        assert_eq!((of_lead.session.as_deref(), of_lead.said), (Some(ID), said));
        assert_eq!(of_lead.transcript, Some("/t/s.jsonl".into()));
        // It could count as a message of the person, and allow tasks.
        let of_another = hears(event, Some("a"));
        assert_eq!(
            (of_another.session, of_another.said),
            (None, notice.clone())
        );
    }
}

#[test]
fn the_tool_for_tasks_is_no_command_and_what_a_lead_is_told_goes_next_to_the_message() {
    let hook = Codex.hook().unwrap();
    let input = json!({
        "session_id": ID, "cwd": "/copy", "hook_event_name": "PreToolUse",
        "tool_name": format!("mcp__{SERVER}__add_task"), "tool_input": { "title": "a" },
    });
    let message = (hook.read)(input.to_string().as_bytes()).unwrap();
    let Said::Asks { operation, .. } = message.said else {
        panic!("{message:?}");
    };
    assert!(
        matches!(operation, Operation::Other { .. }),
        "{operation:?}"
    );

    let more = json!({ "hookEventName": "UserPromptSubmit", "additionalContext": "It is old." });
    let told = Told {
        stdout: json!({ "hookSpecificOutput": more }).to_string(),
        ..Told::default()
    };
    assert_eq!((hook.tell_more.unwrap())("It is old."), told);
}

#[test]
fn an_older_codex_or_one_that_nobody_knows_is_no_lead() {
    for printed in [
        "codex-cli 0.180.0\n",
        "codex-cli 0.180.1",
        "codex-cli 0.181.0-alpha.2",
        "codex-cli 1.0.0",
        // A script can say something of its own before that.
        "Now using node 0.22.1\ncodex-cli 0.200.0",
    ] {
        assert_eq!(check_version(printed.as_bytes()), Ok(()), "{printed}");
    }
    for (printed, is) in [
        ("codex-cli 0.179.9\n", "this is 0.179.9"),
        ("codex-cli 0.180.0-alpha.1", "this is 0.180.0-alpha.1"),
        ("Now using node 22.1.0\ncodex-cli 0.99.0", "this is 0.99.0"),
        ("22.1.0", "this one does not say its version"),
        ("", "this one does not say its version"),
        ("codex-cli 0.180", "this one does not say its version"),
        ("codex-cli 0.180.0.1", "this one does not say its version"),
        ("codex-cli latest", "this one does not say its version"),
    ] {
        let why = check_version(printed.as_bytes()).unwrap_err();
        assert!(why.starts_with("only Codex 0.180.0 or a later version "));
        assert!(why.ends_with(is), "{printed}: {why}");
    }
}
