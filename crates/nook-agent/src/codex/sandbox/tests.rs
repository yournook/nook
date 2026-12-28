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
            of_user: None,
            temporary: None,
            worktree: &self.0.join("worktree"),
            // Nothing that is only read is opened to be written.
            reads: &["/src/api"],
            files: "/n/files".as_ref(),
            nook: "/nook".as_ref(),
            conversation: Conversation::New("new"),
            before_end: None,
            is_lead: false,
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
