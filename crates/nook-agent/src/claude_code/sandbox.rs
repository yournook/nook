//! The settings that turn on the sandbox of Claude Code, see section 1.9 of
//! `docs/agent-behavior.md`.
//!
//! Hooks run outside of it, so `nook hook` reaches the daemon without an opening.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::Temporary;
use crate::sandbox::{Sandbox, real};

/// The programs that the sandbox needs on Linux, each with its package. Without one, Claude Code
/// would not start either, but does not say what to install.
pub(super) const PROGRAMS: [(&str, &str); 2] = [("bwrap", "bubblewrap"), ("socat", "socat")];

/// Where PostgreSQL and MySQL listen on macOS unless they are told otherwise. Many programs
/// connect there and not to a port. `/tmp` is a link to `/private/tmp` there, and one of the two
/// paths opens a socket for both.
const DATABASES: [&str; 2] = ["/tmp/.s.PGSQL.5432", "/tmp/mysql.sock"];

/// The variable with the file of Nook that keeps the Git of the agent from pushing.
const GIT_CONFIG: &str = "GIT_CONFIG_SYSTEM";

/// Turns the sandbox on in `settings`, which can have settings of the user for it. The agent has
/// the variables `environment`.
pub(super) fn turn_on(
    settings: &mut Map<String, Value>,
    sandbox: &Sandbox,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<(), String> {
    let own = object_in(settings, "sandbox", "sandbox")?;
    if own.contains_key("excludedCommands") {
        return Err(
            "`sandbox.excludedCommands` in its settings lets commands run outside of the \
             sandbox: take it out, or set sandbox = false in its [[agent]]"
                .to_owned(),
        );
    }
    for (key, value) in [
        ("enabled", true),
        ("failIfUnavailable", true),
        // Otherwise the agent can run a command that failed again outside of the sandbox.
        ("allowUnsandboxedCommands", false),
    ] {
        own.insert(key.to_owned(), value.into());
    }
    // Otherwise commands in the sandbox may run although the user did not allow them.
    own.entry("autoAllowBashIfSandboxed")
        .or_insert_with(|| false.into());
    let writable = sandbox.writable(environment)?;
    let filesystem = object_in(own, "filesystem", "sandbox.filesystem")?;
    set(
        filesystem,
        "allowWrite",
        json!(writable),
        "`sandbox.filesystem.allowWrite` is in its settings: name these directories in \
         `sandbox_write` of its [[agent]] instead",
    )?;
    if let Some(first) = environment.get(OsStr::new(GIT_CONFIG)) {
        // Git ends with an error if it is there and cannot be read. The user can have closed a
        // directory around it with `denyRead`, also in settings that Nook does not see.
        add_path(filesystem, "allowRead", &real(Path::new(first)))?;
    }
    let network = object_in(own, "network", "sandbox.network")?;
    set(
        network,
        "allowedDomains",
        json!(sandbox.hosts),
        "`sandbox.network.allowedDomains` is in its settings: name these hosts in \
         `sandbox_hosts` of its [[agent]] instead",
    )?;
    set(
        network,
        "allowLocalBinding",
        json!(sandbox.localhost),
        "`sandbox.network.allowLocalBinding` is in its settings: set `sandbox_localhost` of its \
         [[agent]] instead",
    )?;
    if sandbox.localhost {
        let sockets = { network.entry("allowUnixSockets") }.or_insert_with(|| json!([]));
        let sockets = sockets
            .as_array_mut()
            .ok_or("`sandbox.network.allowUnixSockets` in its settings is not a list")?;
        sockets.extend(DATABASES.map(Value::from));
        // Tests talk over sockets of their own there, such as the parallel ones of Rails. A
        // directory opens all sockets below it.
        sockets.push(temporary(environment).into());
    }
    Ok(())
}

/// Lets commands also write to the directory `temporary` of the task, but not to its mark, in
/// `settings` in which the sandbox is on. Claude Code gives commands another `TMPDIR`, but its
/// own tools and the checks use this one, so a command can be told to change a file in it.
pub(super) fn open_temporary(
    settings: &mut Map<String, Value>,
    temporary: &Temporary<'_>,
) -> Result<(), String> {
    let own = object_in(settings, "sandbox", "sandbox")?;
    let filesystem = object_in(own, "filesystem", "sandbox.filesystem")?;
    // The system compares paths without links.
    let dir = real(temporary.dir);
    add_path(filesystem, "denyWrite", &dir.join(temporary.mark))?;
    add_path(filesystem, "allowWrite", &dir)
}

/// Adds `path` to the list `key` in `filesystem`, which can have paths of the user.
fn add_path(filesystem: &mut Map<String, Value>, key: &str, path: &Path) -> Result<(), String> {
    let path = { path.to_str() }.ok_or("the path of its temporary files is not UTF-8")?;
    list_in(filesystem, key, "sandbox.filesystem")?.push(path.into());
    Ok(())
}

/// Keeps commands from writing to `dirs`, in `settings` in which the sandbox is on. That counts
/// for more than an opening for a directory around one of them.
pub(super) fn close(settings: &mut Map<String, Value>, dirs: &[&str]) -> Result<(), String> {
    let own = object_in(settings, "sandbox", "sandbox")?;
    let filesystem = object_in(own, "filesystem", "sandbox.filesystem")?;
    let closed = list_in(filesystem, "denyWrite", "sandbox.filesystem")?;
    closed.extend(dirs.iter().map(|&dir| Value::from(dir)));
    Ok(())
}

/// The directory for temporary files that Claude Code gives to commands in the sandbox, for an
/// agent with the variables `environment`. All agents of the user share it.
fn temporary(environment: &BTreeMap<OsString, OsString>) -> String {
    let parent = environment.get(OsStr::new("CLAUDE_CODE_TMPDIR"));
    let parent = parent.and_then(|dir| dir.to_str());
    let parent = parent.filter(|dir| !dir.is_empty()).unwrap_or("/tmp");
    let user = rustix::process::getuid().as_raw();
    format!("{}/claude-{user}", parent.trim_end_matches('/'))
}

/// Adds `key` to `table`. Fails with `taken` if the user has it there, because the `[[agent]]`
/// has a key for it, which Nook checks and shows.
fn set(table: &mut Map<String, Value>, key: &str, value: Value, taken: &str) -> Result<(), String> {
    match table.insert(key.to_owned(), value) {
        None => Ok(()),
        Some(_) => Err(taken.to_owned()),
    }
}

/// The object `key` in `parent`, which is created if it is missing. `path` is its name for the
/// user.
pub(super) fn object_in<'a>(
    parent: &'a mut Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    parent
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("`{path}` in its settings is not an object"))
}

/// The list `key` in `parent`, which is created if it is missing. `path` is the name of `parent`
/// for the user.
pub(super) fn list_in<'a>(
    parent: &'a mut Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a mut Vec<Value>, String> {
    parent
        .entry(key)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| format!("`{path}.{key}` in its settings is not a list"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::symlink;

    use serde_json::{Map, Value, json};

    use super::super::hook::start;
    use super::turn_on;
    use crate::{Conversation, Sandbox, StartContext, Temporary};

    /// The settings `own` with `sandbox`, for an agent whose home does not exist.
    fn turned_on(own: &Value, sandbox: &Sandbox) -> Result<Value, String> {
        let mut settings = own.as_object().unwrap().clone();
        let environment = BTreeMap::from([("HOME".into(), "/no-home/me".into())]);
        turn_on(&mut settings, sandbox, &environment)?;
        Ok(Value::Object(settings))
    }

    fn reaching(hosts: &[&str]) -> Sandbox {
        Sandbox {
            hosts: hosts.iter().map(|&host| host.to_owned()).collect(),
            ..Sandbox::default()
        }
    }

    fn with_localhost() -> Sandbox {
        Sandbox {
            localhost: true,
            ..Sandbox::default()
        }
    }

    #[test]
    fn no_command_gets_out_of_the_sandbox_and_only_the_hosts_are_open() {
        for hosts in [&[][..], &["crates.io", "*.example.com"]] {
            let expected = json!({ "sandbox": {
                "enabled": true,
                "failIfUnavailable": true,
                "allowUnsandboxedCommands": false,
                "autoAllowBashIfSandboxed": false,
                "filesystem": { "allowWrite": [] },
                "network": { "allowedDomains": hosts, "allowLocalBinding": false },
            } });
            assert_eq!(turned_on(&json!({}), &reaching(hosts)), Ok(expected));
        }
    }

    #[test]
    fn the_directories_of_the_agent_are_open_and_one_that_undoes_the_sandbox_is_an_error() {
        let writing = |write: &[&str]| Sandbox {
            write: write.iter().map(|&dir| dir.to_owned()).collect(),
            ..Sandbox::default()
        };
        let settings = turned_on(&json!({}), &writing(&["~/.cache/uv", "/no-cache"]));
        assert_eq!(
            settings.unwrap()["sandbox"]["filesystem"],
            json!({ "allowWrite": ["/no-home/me/.cache/uv", "/no-cache"] })
        );
        let error = turned_on(&json!({}), &writing(&["/no-home/me"])).unwrap_err();
        assert!(error.contains("get around the sandbox"), "{error}");
    }

    #[test]
    fn the_temporary_files_of_the_task_are_open_but_not_their_mark() {
        let root = std::env::temp_dir().join(format!("nook-claude-tmp-{}", std::process::id()));
        fs::create_dir_all(root.join("tmp/app/7")).unwrap();
        symlink("tmp", root.join("link")).unwrap();
        let started_with = |filesystem: Value| {
            let own = json!({ "sandbox": { "filesystem": filesystem } });
            start(&StartContext {
                args: &["--settings".to_owned(), own.to_string()],
                sandbox: Some(&Sandbox {
                    write: vec!["/no-cache".to_owned()],
                    ..Sandbox::default()
                }),
                environment: &BTreeMap::from([
                    ("HOME".into(), "/no-home/me".into()),
                    ("PATH".into(), root.join("bin").into()),
                ]),
                conversation: Conversation::New("new"),
                before_end: None,
                temporary: Some(Temporary {
                    dir: &root.join("link/app/7"),
                    mark: ".mark",
                }),
                worktree: "/w".as_ref(),
                reads: &[],
                files: "/n/files".as_ref(),
                nook: "/nook".as_ref(),
            })
        };
        fs::create_dir_all(root.join("bin")).unwrap();
        for (program, _) in super::PROGRAMS {
            fs::write(root.join("bin").join(program), "").unwrap();
        }
        let started = started_with(json!({ "denyWrite": ["/mine"] })).unwrap();
        let refused = started_with(json!({ "denyWrite": "/mine" })).unwrap_err();
        let dir = root.canonicalize().unwrap().join("tmp/app/7");
        fs::remove_dir_all(&root).unwrap();

        let settings: Value = serde_json::from_str(&started.files[0].1).unwrap();
        assert_eq!(
            settings["sandbox"]["filesystem"],
            json!({
                "allowWrite": ["/no-cache", dir],
                "denyWrite": ["/mine", dir.join(".mark")],
            })
        );
        assert_eq!(
            refused,
            "`sandbox.filesystem.denyWrite` in its settings is not a list"
        );
    }

    /// Many people close their home and open only the worktree.
    #[test]
    fn git_can_read_the_file_of_nook_also_if_the_user_closed_the_directory_around_it() {
        let root = std::env::temp_dir().join(format!("nook-claude-git-{}", std::process::id()));
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::write(root.join("tmp/7.gitconfig"), "").unwrap();
        symlink("tmp", root.join("link")).unwrap();
        let file = root.canonicalize().unwrap().join("tmp/7.gitconfig");
        let environment = BTreeMap::from([(
            "GIT_CONFIG_SYSTEM".into(),
            root.join("link/7.gitconfig").into(),
        )]);
        let read_with = |filesystem: Value| {
            let own = json!({ "sandbox": { "filesystem": filesystem } });
            let mut settings = own.as_object().unwrap().clone();
            turn_on(&mut settings, &Sandbox::default(), &environment)?;
            Ok(settings["sandbox"]["filesystem"].clone())
        };
        let alone = read_with(json!({}));
        let own = read_with(json!({ "denyRead": ["~/"], "allowRead": ["."] }));
        let wrong = read_with(json!({ "allowRead": "." }));
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(alone, Ok(json!({ "allowWrite": [], "allowRead": [file] })));
        let expected = json!({
            "allowWrite": [],
            "denyRead": ["~/"],
            "allowRead": [".", file],
        });
        assert_eq!(own, Ok(expected));
        let why = "`sandbox.filesystem.allowRead` in its settings is not a list";
        assert_eq!(wrong, Err(why.to_owned()));
    }

    #[test]
    fn this_machine_is_open_with_its_databases_and_the_sockets_of_the_user() {
        let temporary = format!("/tmp/claude-{}", rustix::process::getuid().as_raw());
        let opened = ["/tmp/.s.PGSQL.5432", "/tmp/mysql.sock", &temporary];
        let own = json!({ "sandbox": { "network": { "allowUnixSockets": ["/run/a.sock"] } } });
        for (own, sockets) in [
            (json!({}), opened.to_vec()),
            (own, [&["/run/a.sock"][..], &opened].concat()),
        ] {
            let settings = turned_on(&own, &with_localhost()).unwrap();
            assert_eq!(
                settings["sandbox"]["network"],
                json!({
                    "allowedDomains": [],
                    "allowLocalBinding": true,
                    "allowUnixSockets": sockets,
                })
            );
        }
    }

    #[test]
    fn the_sockets_of_tests_are_open_where_claude_code_is_told_to_keep_temporary_files() {
        let user = rustix::process::getuid().as_raw();
        for (dir, parent) in [
            ("/scratch", "/scratch"),
            ("/scratch/", "/scratch"),
            ("", "/tmp"),
        ] {
            let mut settings = Map::new();
            let environment = BTreeMap::from([("CLAUDE_CODE_TMPDIR".into(), dir.into())]);
            turn_on(&mut settings, &with_localhost(), &environment).unwrap();
            let sockets = &settings["sandbox"]["network"]["allowUnixSockets"];
            let last = sockets.as_array().unwrap().last().unwrap();
            assert_eq!(last, &format!("{parent}/claude-{user}"), "{dir:?}");
        }
    }

    #[test]
    fn the_other_settings_of_the_user_stay_and_none_turns_the_sandbox_off() {
        let own = json!({ "model": "haiku", "sandbox": {
            "enabled": false,
            "failIfUnavailable": false,
            "allowUnsandboxedCommands": true,
            "autoAllowBashIfSandboxed": true,
            "filesystem": { "denyRead": ["~/.aws"] },
            "network": { "allowUnixSockets": ["/run/a.sock"] },
        } });
        let expected = json!({ "model": "haiku", "sandbox": {
            "enabled": true,
            "failIfUnavailable": true,
            "allowUnsandboxedCommands": false,
            "autoAllowBashIfSandboxed": true,
            "filesystem": { "denyRead": ["~/.aws"], "allowWrite": [] },
            "network": {
                "allowUnixSockets": ["/run/a.sock"],
                "allowedDomains": ["crates.io"],
                "allowLocalBinding": false,
            },
        } });
        assert_eq!(turned_on(&own, &reaching(&["crates.io"])), Ok(expected));
    }

    #[test]
    fn settings_that_say_something_else_than_the_agent_are_an_error() {
        for (own, reason) in [
            (json!(true), "`sandbox` in its settings is not an object"),
            (
                json!({ "filesystem": [] }),
                "`sandbox.filesystem` in its settings is not an object",
            ),
            (
                json!({ "network": [] }),
                "`sandbox.network` in its settings is not an object",
            ),
            (
                json!({ "network": { "allowUnixSockets": true } }),
                "`sandbox.network.allowUnixSockets` in its settings is not a list",
            ),
            (
                json!({ "excludedCommands": ["docker"] }),
                "`sandbox.excludedCommands` in its settings lets commands run outside of the \
                 sandbox: take it out, or set sandbox = false in its [[agent]]",
            ),
            (
                json!({ "filesystem": { "allowWrite": ["~/.npm"] } }),
                "`sandbox.filesystem.allowWrite` is in its settings: name these directories in \
                 `sandbox_write` of its [[agent]] instead",
            ),
            (
                json!({ "network": { "allowedDomains": ["github.com"] } }),
                "`sandbox.network.allowedDomains` is in its settings: name these hosts in \
                 `sandbox_hosts` of its [[agent]] instead",
            ),
            (
                json!({ "network": { "allowLocalBinding": true } }),
                "`sandbox.network.allowLocalBinding` is in its settings: set `sandbox_localhost` \
                 of its [[agent]] instead",
            ),
        ] {
            let error = turned_on(&json!({ "sandbox": own }), &with_localhost());
            assert_eq!(error, Err(reason.to_owned()));
        }
    }
}
