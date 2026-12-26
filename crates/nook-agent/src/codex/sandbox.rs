//! The arguments that turn on the sandbox of Codex, see section 2.8 of `docs/agent-behavior.md`.
//!
//! Hooks run outside of it, so `nook hook` reaches the daemon without an opening.
//!
//! Codex has two ways to choose a sandbox: a mode, and a profile, which can open hosts one by
//! one. Nobody has tried what it does with both, so whatever else chooses one is an error.

use std::ffi::OsStr;
use std::path::Path;

use super::args::{self, SANDBOX, config, overridden};
use super::hook::quoted;
use crate::options::take;
use crate::sandbox::{Sandbox, check_programs, real};
use crate::{Reader, StartContext};

/// The program that the sandbox needs on Linux, and its package. Without it, Codex uses one of
/// its own, which may not start, and nobody knows what then happens to a command.
const PROGRAMS: [(&str, &str); 1] = [("bwrap", "bubblewrap")];

const WRITES: &str = "workspace-write";
const READS: &str = "read-only";

/// The mode without a sandbox.
const NONE: &str = "danger-full-access";

/// The feature that limits the hosts. Without it, a profile with a network opens all of them.
const PROXY: &str = "network_proxy";

/// The key with the directories that commands may write to, only for [`WRITES`].
const ROOTS: &str = "sandbox_workspace_write.writable_roots";

/// The option that opens one more such directory.
const ADD_DIR: &str = "--add-dir";

/// The keys that decide about the sandbox, each with everything below it.
const DECIDING: [&str; 6] = [
    "approval_policy",
    "default_permissions",
    "features.network_proxy",
    "permissions",
    "sandbox_mode",
    "sandbox_workspace_write.network_access",
];

/// Takes the mode out of the arguments `user`, and returns those for `sandbox`. The mode says
/// what the agent may write, so Nook does not choose it.
pub(super) fn turn_on(
    user: &mut Vec<String>,
    sandbox: &Sandbox,
    context: &StartContext<'_>,
) -> Result<Vec<String>, String> {
    check_programs(std::env::consts::OS, context.environment, &PROGRAMS)?;
    check_args(user)?;
    let mode = take(user, &SANDBOX)?.pop().ok_or_else(|| {
        format!(
            "its sandbox needs to know whether it may write: add \"--sandbox\", \"{WRITES}\" to its \
             args and its interactive_args"
        )
    })?;
    if ![WRITES, READS].contains(&mode.as_str()) {
        return Err(format!(
            "`--sandbox {mode}` in its args is no sandbox that Nook knows: use {WRITES} or {READS}, \
             or set sandbox = false in its [[agent]]"
        ));
    }
    if sandbox.localhost {
        return Err(
            "`sandbox_localhost` of its [[agent]] is true, and nobody has tried how Codex opens \
             only this machine: take it out, or set sandbox = false"
                .to_owned(),
        );
    }
    let writable = sandbox.writable(context.environment)?;
    if !writable.is_empty() && (mode != WRITES || !sandbox.hosts.is_empty()) {
        return Err(format!(
            "`sandbox_write` of its [[agent]] needs `--sandbox {WRITES}` in its args and no \
             `sandbox_hosts`: nobody has tried what Codex makes of anything else"
        ));
    }
    let mut added = if sandbox.hosts.is_empty() {
        check_files(context, "default_permissions")?;
        let mut added = vec!["--sandbox".to_owned(), mode];
        added.extend(config("sandbox_workspace_write.network_access", "false"));
        if !writable.is_empty() {
            let dirs: Vec<_> = writable.iter().map(|dir| quoted(dir)).collect();
            added.extend(config(ROOTS, &format!("[{}]", dirs.join(","))));
        }
        added
    } else {
        check_files(context, "sandbox_mode")?;
        with_hosts(&mode, &sandbox.hosts)?
    };
    // Otherwise Codex can ask whether a command may run outside of the sandbox.
    added.extend(config("approval_policy", "\"never\""));
    Ok(added)
}

/// The arguments for a sandbox that reaches `hosts`.
fn with_hosts(mode: &str, hosts: &[String]) -> Result<Vec<String>, String> {
    if mode != WRITES {
        return Err(format!(
            "`sandbox_hosts` of its [[agent]] needs `--sandbox {WRITES}` in its args"
        ));
    }
    if let Some(host) = hosts.iter().find(|host| host.contains('*')) {
        return Err(format!(
            "`sandbox_hosts` of its [[agent]] has {host:?}, and nobody has tried what Codex makes \
             of a `*`: name each host"
        ));
    }
    let domains = hosts
        .iter()
        .map(|host| format!("{}=\"allow\"", quoted(host)));
    let domains = format!("{{{}}}", domains.collect::<Vec<_>>().join(","));
    let mut added = vec!["--enable".to_owned(), PROXY.to_owned()];
    for (key, value) in [
        ("default_permissions", "\"nook\""),
        ("permissions.nook.extends", "\":workspace\""),
        ("permissions.nook.network.enabled", "true"),
        ("permissions.nook.network.domains", &domains),
    ] {
        added.extend(config(key, value));
    }
    Ok(added)
}

/// Fails if the sandbox of `reader` lets commands write in `dir`, which the agent is only to read.
/// Without a sandbox they can write everywhere, so no directory is worse than another one then.
///
/// The settings of the user can choose the mode too. So if the arguments do not, it counts as the
/// one that writes.
pub(super) fn check_read(dir: &str, reader: &Reader<'_>) -> Result<(), String> {
    let mode = take(&mut reader.args.to_vec(), &SANDBOX)?.pop();
    let is_known = mode.is_some_and(|mode| [READS, NONE].contains(&mode.as_str()));
    if is_known || options(reader.args).any(|arg| turns_off(arg)) {
        return Ok(());
    }
    let variable = reader.environment.get(OsStr::new("TMPDIR"));
    let variable = variable.filter(|dir| !dir.is_empty()).map(Path::new);
    let named = { reader.sandbox }.map_or(Ok(Vec::new()), |it| it.writable(reader.environment))?;
    // The user is told of the first one, so those that a setting can change come first.
    let open = { named.iter().map(Path::new) }.chain(reader.temporary.or(variable));
    let mut open = open.chain([Path::new("/tmp")]).map(real);
    let dir = Path::new(dir);
    match open.find(|open| dir.starts_with(open) || open.starts_with(dir)) {
        None => Ok(()),
        Some(open) => Err(format!(
            "the sandbox of Codex lets commands write in {}, so nothing would keep them from \
             changing files in {}",
            open.display(),
            dir.display()
        )),
    }
}

/// What of the arguments `args` can be an option.
fn options(args: &[String]) -> impl Iterator<Item = &String> + Clone {
    args.iter().take_while(|&arg| arg != "--")
}

/// Whether the option `arg` turns the sandbox off.
fn turns_off(arg: &str) -> bool {
    arg.starts_with("--dangerously-bypass-approvals") || arg == "--yolo"
}

/// Fails if something in the arguments `user` could open the sandbox.
fn check_args(user: &[String]) -> Result<(), String> {
    let options = options(user);
    let opens = |arg: &&String| turns_off(arg) || arg.contains(PROXY);
    let keys = overridden(user)?;
    let is_add_dir = |arg: &String| arg.split('=').next() == Some(ADD_DIR);
    let adds_dir = options.clone().any(is_add_dir).then_some(ADD_DIR);
    let names_roots = keys.iter().any(|key| key == ROOTS).then_some(ROOTS);
    if let Some(found) = adds_dir.or(names_roots) {
        return Err(format!(
            "`{found}` is in its args: name these directories in `sandbox_write` of its [[agent]] \
             instead"
        ));
    }
    // The table around a deciding key counts as well.
    let decides = |key: &&String| {
        DECIDING.iter().any(|&deciding| {
            let is_in = |inner: &str, outer: &str| {
                { inner.strip_prefix(outer) }
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            };
            is_in(key, deciding) || is_in(deciding, key)
        })
    };
    let found = options.clone().find(opens);
    match found.or_else(|| keys.iter().find(decides)) {
        None => Ok(()),
        Some(found) => Err(format!(
            "`{found}` in its args decides about its sandbox: take it out, or set sandbox = false \
             in its [[agent]]"
        )),
    }
}

/// Fails if a configuration of Codex has `key`, which chooses a sandbox in the other way.
fn check_files(context: &StartContext<'_>, key: &str) -> Result<(), String> {
    let home =
        args::absolute_home(context).ok_or("there is no HOME, so its settings cannot be found")?;
    for dir in [home, context.worktree.join(".codex")] {
        let path = dir.join("config.toml");
        let shown = path.display();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("could not read its settings {shown}: {error}")),
        };
        let settings: toml::Table = { text.parse() }
            .map_err(|error| format!("the settings {shown} are not TOML: {error}"))?;
        if settings.contains_key(key) {
            return Err(format!(
                "`{key}` in {shown} chooses a sandbox in another way than Nook does here, and \
                 nobody has tried which one counts: take it out, or set sandbox = false in its \
                 [[agent]]"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use crate::codex::Codex;
    use crate::{Adapter as _, Arg, Conversation, Reader, Sandbox, StartContext};

    /// A home and a worktree. On Linux, `bwrap` is there.
    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("nook-{name}-{}", std::process::id()));
            for dir in ["bin", "home/.codex", "worktree/.codex"] {
                fs::create_dir_all(root.join(dir)).unwrap();
            }
            fs::write(root.join("bin/bwrap"), "").unwrap();
            Self(root)
        }

        /// The arguments for an agent with `args` whose sandbox reaches `hosts`, without the
        /// hooks.
        fn started(&self, args: &[&str], hosts: &[&str]) -> Result<Vec<String>, String> {
            let sandbox = Sandbox {
                hosts: hosts.iter().map(|&host| host.to_owned()).collect(),
                ..Sandbox::default()
            };
            self.started_in(&sandbox, args)
        }

        /// The same for any sandbox.
        fn started_in(&self, sandbox: &Sandbox, args: &[&str]) -> Result<Vec<String>, String> {
            let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
            let environment: BTreeMap<OsString, OsString> = BTreeMap::from([
                ("HOME".into(), self.0.join("home").into()),
                ("PATH".into(), self.0.join("bin").into()),
            ]);
            let start = Codex.start(&StartContext {
                args: &args,
                sandbox: Some(sandbox),
                environment: &environment,
                temporary: None,
                worktree: &self.0.join("worktree"),
                // Nothing that is only read is opened to be written.
                reads: &["/src/api"],
                files: "/n/files".as_ref(),
                nook: "/nook".as_ref(),
                conversation: Conversation::New("new"),
                before_end: None,
            })?;
            let args = start.args.into_iter().map(|arg| match arg {
                Arg::Nook(arg) | Arg::User(arg) => arg,
            });
            let mut args: Vec<_> = args.collect();
            let hooks = args.iter().position(|arg| arg == "-c").unwrap();
            args.drain(hooks..hooks + 4);
            Ok(args)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const NEVER: &str = "approval_policy=\"never\"";

    #[test]
    fn without_hosts_the_mode_of_the_user_stays_and_the_network_is_closed() {
        let fixture = Fixture::new("codex-mode");
        let network = "sandbox_workspace_write.network_access=false";
        for mode in ["workspace-write", "read-only"] {
            let on = ["--sandbox", mode, "-c", network, "-c", NEVER];
            assert_eq!(
                fixture.started(&["exec", "-s", mode, "--", "{prompt}"], &[]),
                Ok([&["exec"][..], &on, &["--", "{prompt}"]]
                    .concat()
                    .iter()
                    .map(|&arg| arg.to_owned())
                    .collect())
            );
            let talk = fixture.started(&["--sandbox", mode], &[]).unwrap();
            assert_eq!(talk, [&on[..], &["--no-daemon"]].concat());
        }
    }

    /// Without the feature, the same profile would open the whole network.
    #[test]
    fn hosts_are_opened_one_by_one_with_the_feature_that_limits_them() {
        let fixture = Fixture::new("codex-hosts");
        let args = ["exec", "--sandbox=workspace-write"];
        assert_eq!(
            fixture
                .started(&args, &["crates.io", "github.com"])
                .unwrap(),
            [
                "exec",
                "--enable",
                "network_proxy",
                "-c",
                "default_permissions=\"nook\"",
                "-c",
                "permissions.nook.extends=\":workspace\"",
                "-c",
                "permissions.nook.network.enabled=true",
                "-c",
                "permissions.nook.network.domains={\"crates.io\"=\"allow\",\"github.com\"=\"allow\"}",
                "-c",
                NEVER,
            ]
        );
    }

    #[test]
    fn an_agent_does_not_start_if_its_args_leave_the_sandbox_open_or_unclear() {
        let fixture = Fixture::new("codex-args");
        let write = "--sandbox=workspace-write";
        for (args, hosts, reason) in [
            (vec![], vec![], "add \"--sandbox\", \"workspace-write\""),
            (
                vec!["--sandbox", "danger-full-access"],
                vec![],
                "`--sandbox danger-full-access` in its args is no sandbox",
            ),
            (
                vec!["-s", "read-only"],
                vec!["crates.io"],
                "needs `--sandbox workspace-write`",
            ),
            (vec![write], vec!["a.io", "*.b.io"], "\"*.b.io\""),
            (vec![write, "--yolo"], vec![], "`--yolo` in its args"),
            (
                vec![write, "--dangerously-bypass-approvals-and-sandbox"],
                vec![],
                "`--dangerously-bypass-approvals-and-sandbox` in its args",
            ),
            (
                vec![write, "--disable", "network_proxy"],
                vec!["a.io"],
                "`network_proxy` in its args",
            ),
        ] {
            let error = fixture.started(&[&["exec"], &args[..]].concat(), &hosts);
            let error = error.unwrap_err();
            assert!(error.contains(reason), "{args:?}: {error}");
        }
        for key in [
            "sandbox_mode",
            "approval_policy",
            "permissions.nook.network",
            "sandbox_workspace_write",
            "sandbox_workspace_write.network_access",
            "features",
        ] {
            let error = fixture.started(&["exec", write, "-c", &format!("{key}=1")], &[]);
            let start = format!("`{key}` in its args decides about its sandbox: ");
            assert!(error.unwrap_err().starts_with(&start), "{key}");
        }
    }

    #[test]
    fn directories_are_opened_only_where_codex_is_known_to_do_that() {
        let fixture = Fixture::new("codex-open");
        let mut sandbox = Sandbox {
            write: vec!["~/.cache/uv".to_owned(), "/no-cache".to_owned()],
            ..Sandbox::default()
        };
        let write = ["exec", "-s", "workspace-write"];
        let cache = fixture.0.canonicalize().unwrap().join("home/.cache/uv");
        let roots = format!(
            "sandbox_workspace_write.writable_roots=[\"{}\",\"/no-cache\"]",
            cache.display()
        );
        assert_eq!(
            fixture.started_in(&sandbox, &write).unwrap(),
            [
                "exec",
                "--sandbox",
                "workspace-write",
                "-c",
                "sandbox_workspace_write.network_access=false",
                "-c",
                &roots,
                "-c",
                NEVER,
            ]
        );

        let needs = "`sandbox_write` of its [[agent]] needs `--sandbox workspace-write` in its \
                     args and no `sandbox_hosts`: ";
        let error = fixture.started_in(&sandbox, &["exec", "-s", "read-only"]);
        assert!(error.unwrap_err().starts_with(needs));
        sandbox.hosts = vec!["crates.io".to_owned()];
        let error = fixture.started_in(&sandbox, &write).unwrap_err();
        assert!(error.starts_with(needs), "{error}");

        sandbox.write = vec!["~/.codex".to_owned()];
        let error = fixture.started_in(&sandbox, &write).unwrap_err();
        assert!(error.contains("get around the sandbox"), "{error}");
    }

    /// What Codex with `args` and this home says to reading `dir`, if its commands can write in
    /// `write`, its `TMPDIR` is `variable`, and Nook gives it `temporary` instead.
    fn check_read(
        dir: &str,
        args: &[&str],
        write: Option<&str>,
        variable: Option<&str>,
        temporary: Option<&str>,
    ) -> Result<(), String> {
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        let sandbox = write.map(|dir| Sandbox {
            write: vec![dir.to_owned()],
            ..Sandbox::default()
        });
        let mut environment: BTreeMap<OsString, OsString> =
            BTreeMap::from([("HOME".into(), "/no-home".into())]);
        environment.extend(variable.map(|dir| ("TMPDIR".into(), dir.into())));
        let reader = Reader {
            args: &args,
            sandbox: sandbox.as_ref(),
            environment: &environment,
            temporary: temporary.map(Path::new),
        };
        Codex.reads_others().unwrap()(dir, &reader)
    }

    #[test]
    fn a_directory_is_not_read_where_the_sandbox_lets_commands_write() {
        // It is a link on a Mac.
        let tmp = Path::new("/tmp").canonicalize().unwrap();
        let tmp = tmp.to_str().unwrap();
        let in_tmp = format!("{tmp}/src/api");
        let refused = |open: &str, dir: &str| {
            Err(format!(
                "the sandbox of Codex lets commands write in {open}, so nothing would keep them \
                 from changing files in {dir}"
            ))
        };
        let write = ["exec", "--sandbox", "workspace-write", "--", "{prompt}"];
        // The settings of the user can choose the mode if the arguments do not.
        for args in [&write[..], &["exec"], &["exec", "--", "--yolo"]] {
            let check = |dir| check_read(dir, args, None, None, None);
            assert_eq!(check(&in_tmp), refused(tmp, &in_tmp), "{args:?}");
            assert_eq!(check("/src/api"), Ok(()), "{args:?}");
            assert_eq!(check(&format!("{tmp}-2/api")), Ok(()), "{args:?}");
        }
        // Either nothing is open, or everything is.
        for args in [
            &["exec", "-s", "read-only"][..],
            &["exec", "-s", "danger-full-access"],
            &["exec", "--yolo"],
            &["exec", "--dangerously-bypass-approvals-and-sandbox"],
        ] {
            let check = check_read(&in_tmp, args, None, None, None);
            assert_eq!(check, Ok(()), "{args:?}");
        }

        for (dir, temporary) in [("/ram/api", "/ram"), ("/src/api", "/src/api/tmp")] {
            let expected = refused(temporary, dir);
            for (write_to, variable, given) in [
                (Some(temporary), None, None),
                (None, Some(temporary), None),
                (None, Some("/other"), Some(temporary)),
            ] {
                let check = check_read(dir, &write, write_to, variable, given);
                assert_eq!(check, expected, "{write_to:?} {variable:?} {given:?}");
            }
            let replaced = check_read(dir, &write, None, Some(temporary), Some("/other"));
            assert_eq!(replaced, Ok(()));
        }
        // Read by its real path, also if the variable names a link to it.
        let fixture = Fixture::new("codex-read");
        let (home, link) = (fixture.0.join("home"), fixture.0.join("link"));
        symlink(&home, &link).unwrap();
        let home = home.canonicalize().unwrap();
        let home = home.to_str().unwrap();
        let through_link = check_read(home, &write, None, link.to_str(), None);
        assert_eq!(through_link, refused(home, home));

        // It names no directory.
        assert_eq!(check_read("/src/api", &write, None, Some(""), None), Ok(()));
        let error = check_read("/src/api", &["exec", "-s"], None, None, None);
        assert_eq!(error, Err("-s in its args has no value".to_owned()));
    }

    #[test]
    fn codex_does_not_start_if_only_this_machine_is_to_be_open() {
        let fixture = Fixture::new("codex-localhost");
        let sandbox = Sandbox {
            localhost: true,
            ..Sandbox::default()
        };
        let error = fixture.started_in(&sandbox, &["exec", "-s", "workspace-write"]);
        let error = error.unwrap_err();
        assert!(error.starts_with("`sandbox_localhost` of its "), "{error}");
    }

    #[test]
    fn the_args_open_no_directory_and_the_prompt_is_no_option() {
        let fixture = Fixture::new("codex-roots");
        let start = |args: &[&str]| {
            let args = [&["exec", "-s", "workspace-write"], args].concat();
            fixture.started(&args, &[])
        };
        let roots = "sandbox_workspace_write.writable_roots=[\"/cache\"]";
        assert_eq!(
            start(&["-c", roots]).unwrap_err(),
            "`sandbox_workspace_write.writable_roots` is in its args: name these directories in \
             `sandbox_write` of its [[agent]] instead"
        );
        for args in [&["--add-dir", "/cache"][..], &["--add-dir=/cache"]] {
            assert_eq!(
                start(args).unwrap_err(),
                "`--add-dir` is in its args: name these directories in `sandbox_write` of its \
                 [[agent]] instead"
            );
        }
        let other = "sandbox_workspace_write.exclude_slash_tmp=true";
        for prompt in ["--yolo", "--add-dir"] {
            assert!(start(&["-c", other, "--", prompt]).is_ok(), "{prompt}");
        }
    }

    #[test]
    fn a_configuration_that_chooses_the_sandbox_in_the_other_way_is_an_error() {
        let fixture = Fixture::new("codex-files");
        let start = |hosts: &[&str]| fixture.started(&["exec", "-s", "workspace-write"], hosts);
        for file in ["home/.codex/config.toml", "worktree/.codex/config.toml"] {
            let path = fixture.0.join(file);
            fs::write(&path, "sandbox_mode = \"read-only\"\n").unwrap();
            assert!(start(&[]).is_ok());
            let error = start(&["crates.io"]).unwrap_err();
            let expected = format!("`sandbox_mode` in {} chooses", path.display());
            assert!(error.starts_with(&expected), "{error}");

            fs::write(&path, "default_permissions = \"mine\"\n").unwrap();
            assert!(start(&["crates.io"]).is_ok());
            let error = start(&[]).unwrap_err();
            assert!(error.starts_with("`default_permissions` in "), "{error}");

            fs::write(&path, "x").unwrap();
            assert!(start(&[]).unwrap_err().contains("are not TOML: "));
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            let error = start(&[]).unwrap_err();
            assert!(error.starts_with("could not read its settings"), "{error}");
            fs::remove_dir(&path).unwrap();
        }
    }
}
