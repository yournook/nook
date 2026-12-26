//! Keeping the Git of an agent from pushing.
//!
//! Git takes options from variables, which every script that the agent starts inherits. Nook
//! uses them to change the address of a push into one that cannot exist. The address of a
//! fetch stays, and so does a local one, because tests push to local repositories.
//!
//! Git puts [`NOWHERE`] in front of an address that begins with a prefix, and the longest
//! prefix wins. The empty one is for every address, also of a remote that the agent adds. It
//! loses against a `pushInsteadOf` of the user, and it does not apply to a `pushurl`. So the
//! remotes that are there when the agent starts also get a `pushurl` of their own.
//!
//! Git pushes to each `pushurl` in their order, and ends at the first one that does not exist.
//! The variables come after the configuration of the repository, and only Git since 2.46 lets
//! an empty `pushurl` take back those before it. So [`NOWHERE`] also comes before all others, in
//! a file that Git reads in the place of the configuration of the system, which it includes.
//!
//! This is no boundary: an agent can remove the variables.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::environment::Environment;
use crate::git::{Git, Hooks, without_logins};
use crate::{Error, private};

/// Where a push goes instead. It cannot exist, because `/dev/null` is no directory, and Git
/// prints it when the push fails.
const NOWHERE: &str =
    "/dev/null/An agent cannot push. End your work, and Nook pushes it after the checks passed./";

/// How an address begins that is on this machine.
const LOCAL: [&str; 3] = ["/", ".", "file://"];

/// How many options the environment sets. Without it, Git reads none of them.
pub(crate) const COUNT: &str = "GIT_CONFIG_COUNT";

/// The file that Git reads before all others.
pub(crate) const SYSTEM: &str = "GIT_CONFIG_SYSTEM";

/// The addresses of a remote.
#[derive(Debug, Default)]
struct Remote {
    urls: Vec<String>,
    /// Where pushes go instead, if there are any.
    push_urls: Vec<String>,
    /// Every address on another machine, also one that an empty one took back. A Git before
    /// 2.46 still uses it.
    far: Vec<String>,
    /// Whether a `pushurl` is one of them.
    has_far_push_url: bool,
}

impl Remote {
    /// Where Git since 2.46 pushes to.
    fn pushed_to(&self) -> &[String] {
        if self.push_urls.is_empty() {
            &self.urls
        } else {
            &self.push_urls
        }
    }

    fn is_pushed_far(&self) -> bool {
        !self.pushed_to().iter().all(|address| is_local(address))
    }
}

/// `environment` for an agent in `worktree`, in which Git does not push to another machine.
/// The options that `environment` already gives to Git stay. `first` is written for it, and has
/// to be there as long as the agent runs.
///
/// # Errors
///
/// Fails if Git cannot read its configuration there, if `first` cannot be written, and if Git
/// would still push to another machine.
pub(crate) fn without_push(
    environment: &Environment,
    worktree: &Path,
    first: &Path,
) -> Result<Environment, Error> {
    let remotes = remotes(environment, worktree)?;
    let system = system_file(environment, worktree)?;
    let written = private::create_parent(first)
        .and_then(|()| private::replace(first, &first_file(&remotes, system.as_deref())));
    written
        .map_err(|error| Error::failed(format!("could not write {}", first.display()), error))?;

    let changed = with_options(environment, options(&remotes), first);
    let listed = Git::new(Hooks::Off, Some(&changed), worktree).args(["remote", "-v"]);
    let listed = listed.text()?;
    let elsewhere = pushed_elsewhere(&listed);
    if elsewhere.is_empty() {
        return Ok(changed);
    }
    Err(Error::other(format!(
        "the agent was not started, because its Git could push to {} before the checks; install \
         Git 2.43 or later",
        without_logins(&elsewhere.join(", "))
    )))
}

/// The addresses on other machines that a push to a remote reaches, if `listed` is the output of
/// `git remote -v`.
fn pushed_elsewhere(listed: &str) -> Vec<&str> {
    // The remote whose pushes have ended.
    let mut ended = None;
    let addresses = listed.lines().filter_map(|line| {
        let (name, address) = line.strip_suffix(" (push)")?.split_once('\t')?;
        if address.starts_with(NOWHERE) {
            ended = Some(name);
        }
        // Git before 2.46 lists an empty one too, and cannot push to it.
        let is_reached = ended != Some(name) && !address.is_empty() && !is_local(address);
        is_reached.then_some(address)
    });
    addresses.collect()
}

/// `environment` in which Git reads `first` before all others, and `options` after those that
/// it has.
fn with_options(
    environment: &Environment,
    options: Vec<(String, String)>,
    first: &Path,
) -> Environment {
    let count = environment.variables().get(OsStr::new(COUNT));
    // Git takes an empty one for 0, and has just refused any other that is not a number.
    let start = count.and_then(|count| count.to_str()?.trim().parse().ok());
    let start: usize = start.unwrap_or(0);
    let mut added = BTreeMap::from([
        (COUNT.to_owned(), (start + options.len()).to_string()),
        (SYSTEM.to_owned(), first.display().to_string()),
        // Else Git does not read it. What the user leaves out with this is not included.
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "0".to_owned()),
    ]);
    for (index, (key, value)) in (start..).zip(options) {
        added.insert(format!("GIT_CONFIG_KEY_{index}"), key);
        added.insert(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    environment.with_overrides(&added)
}

/// The configuration of the system that Git reads in `environment`, if it has any.
fn system_file(environment: &Environment, worktree: &Path) -> Result<Option<PathBuf>, Error> {
    let entries = Git::new(Hooks::Off, Some(environment), worktree)
        .args([
            "config",
            "--list",
            "--null",
            "--show-scope",
            "--show-origin",
        ])
        .entries()?;
    let (entries, _) = entries.as_chunks();
    // The files that it includes come after its own option for that.
    let first = entries.iter().find_map(|[scope, origin, _]| {
        let file = origin.strip_prefix("file:")?;
        (scope == "system").then(|| worktree.join(file))
    });
    Ok(first)
}

/// What Git reads first: a `pushurl` for each remote with a push to another machine, and then
/// `system`.
fn first_file(remotes: &BTreeMap<String, Remote>, system: Option<&Path>) -> Vec<u8> {
    let quoted = |text: &str| text.replace('\\', r"\\").replace('"', "\\\"");
    let mut text = String::new();
    for (name, remote) in remotes {
        if remote.has_far_push_url || remote.is_pushed_far() {
            let name = quoted(name);
            text.extend(["[remote \"", &name, "\"]\n\tpushurl = \"", NOWHERE, "\"\n"]);
        }
    }
    if let Some(system) = system {
        let system = quoted(&system.display().to_string());
        text.extend(["[include]\n\tpath = \"", &system, "\"\n"]);
    }
    text.into_bytes()
}

/// The remotes in the configuration that Git has in `worktree`, by name.
fn remotes(environment: &Environment, worktree: &Path) -> Result<BTreeMap<String, Remote>, Error> {
    let of_remotes = r"^remote\..*\.(url|pushurl)$";
    let found = Git::new(Hooks::Off, Some(environment), worktree)
        .args(["config", "--null", "--get-regexp", of_remotes])
        .find()?;
    let found = String::from_utf8_lossy(&found.unwrap_or_default()).into_owned();
    let mut remotes: BTreeMap<String, Remote> = BTreeMap::new();
    for entry in found.split_terminator('\0') {
        // An option without a value has no line for it, and Git refuses it here.
        let Some((key, address)) = entry.split_once('\n') else {
            continue;
        };
        let named = key.strip_prefix("remote.");
        let Some((name, option)) = named.and_then(|named| named.rsplit_once('.')) else {
            continue;
        };
        let remote = remotes.entry(name.to_owned()).or_default();
        let is_far = !address.is_empty() && !is_local(address);
        if is_far {
            remote.far.push(address.to_owned());
        }
        let addresses = if option == "pushurl" {
            remote.has_far_push_url |= is_far;
            &mut remote.push_urls
        } else {
            &mut remote.urls
        };
        if address.is_empty() {
            // It takes back those before it.
            addresses.clear();
        } else {
            addresses.push(address.to_owned());
        }
    }
    Ok(remotes)
}

/// The options that keep Git from pushing, each with its value.
fn options(remotes: &BTreeMap<String, Remote>) -> Vec<(String, String)> {
    let instead_of = |base: &str, prefix: &str| {
        let key = format!("url.{base}.pushInsteadOf");
        (key, prefix.to_owned())
    };
    let mut options = vec![instead_of(NOWHERE, "")];
    options.extend(LOCAL.map(|local| instead_of(local, local)));
    for (name, remote) in remotes {
        for address in &remote.far {
            // The agent may write the address out, with or without the end.
            let address = address.strip_suffix(".git").unwrap_or(address);
            options.push(instead_of(NOWHERE, address));
        }
        if !remote.is_pushed_far() {
            continue;
        }
        let key = format!("remote.{name}.pushurl");
        // Since 2.46, Git takes back all others by this, so that the local ones get a push.
        options.push((key.clone(), String::new()));
        options.extend(remote.pushed_to().iter().map(|address| {
            let address = if is_local(address) { address } else { NOWHERE };
            (key.clone(), address.to_owned())
        }));
    }
    options
}

fn is_local(address: &str) -> bool {
    LOCAL.iter().any(|local| address.starts_with(local))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use nook_test_support::{TempHome, TestRepo, git, isolate_git, stderr_of, write_executable};

    use super::{NOWHERE, pushed_elsewhere, without_push};
    use crate::environment::Environment;

    const REFUSED: &str =
        "An agent cannot push. End your work, and Nook pushes it after the checks passed.";

    /// Which Git the agent has.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Reads {
        /// The one of this machine, whatever its version is.
        AsInstalled,
        /// One that takes an empty `pushurl` for an address, as Git before 2.46 does. A push
        /// goes to the addresses before it first, and ends at the empty one without the reason.
        EmptyAsAddress,
    }

    const BOTH: [Reads; 2] = [Reads::AsInstalled, Reads::EmptyAsAddress];

    /// Puts another address in the place of an empty one, unless Git only prints the
    /// configuration, and then starts the Git in PATH, which is that of the machine.
    const EMPTY_AS_ADDRESS: &str = r#"
case " $* " in
    *" config "*) exec git "$@" ;;
esac
index=0
while [ "$index" -lt "${GIT_CONFIG_COUNT:-0}" ]; do
    eval "key=\$GIT_CONFIG_KEY_$index value=\$GIT_CONFIG_VALUE_$index"
    case "$key=$value" in
        remote.*.pushurl=) export "GIT_CONFIG_VALUE_$index=/an-empty-address" ;;
    esac
    index=$((index + 1))
done
exec git "$@"
"#;

    /// The variables for a `git` that does `script`, in which PATH has that of the machine.
    fn other_git(home: &TempHome, script: &str) -> (&'static str, String) {
        let bin = home.path().join("other-git");
        fs::create_dir_all(&bin).unwrap();
        let path = std::env::var("PATH").unwrap();
        let script = format!("#!/bin/sh\nPATH='{path}'\nexport PATH\n{script}");
        write_executable(&bin.join("git"), &script);
        ("PATH", format!("{}:{path}", bin.display()))
    }

    /// The environment of an agent whose daemon has `variables`, with the Git that `reads`
    /// stands for, and in which `ssh` fails with the text `ssh was started`.
    fn environment(
        reads: Reads,
        home: &TempHome,
        repo: &TestRepo,
        variables: &[(&str, &str)],
    ) -> Environment {
        let (name, path) = other_git(home, EMPTY_AS_ADDRESS);
        let mut variables = variables.to_vec();
        if reads == Reads::EmptyAsAddress {
            variables.push((name, &path));
        }
        without_push(&before(&variables), repo.path(), &first(home)).unwrap()
    }

    /// The file that Git reads first. Its directory is not there yet.
    fn first(home: &TempHome) -> PathBuf {
        home.path().join("of-nook/gitconfig")
    }

    /// The environment before Nook changes it.
    fn before(variables: &[(&str, &str)]) -> Environment {
        let mut isolated = Command::new("git");
        isolate_git(&mut isolated);
        let isolated = { isolated.get_envs() }
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())));
        let others = [
            ("PATH", std::env::var("PATH").unwrap()),
            (
                "GIT_SSH_COMMAND",
                "echo 'ssh was started' >&2; false".to_owned(),
            ),
        ];
        let others = others.map(|(name, value)| (name.into(), value.into()));
        let given = variables.iter();
        let given = given.map(|&(name, value)| (name.into(), value.into()));
        isolated.chain(others).chain(given).collect()
    }

    /// A repository with a commit, next to the empty repository `local.git`.
    fn repository(home: &TempHome) -> TestRepo {
        git(home.path(), &["init", "-q", "--bare", "local.git"]);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("a commit");
        repo
    }

    /// Whether an empty `pushurl` takes back those before it, as in Git since 2.46.
    fn takes_back(reads: Reads, repo: &TestRepo) -> bool {
        let options = ["/before", "", "/after"].map(|url| format!("remote.a.pushurl={url}"));
        let mut args: Vec<_> = options.iter().flat_map(|option| ["-c", option]).collect();
        args.extend(["remote", "-v"]);
        reads == Reads::AsInstalled && !repo.git(&args).contains("/before")
    }

    /// What Git says in `environment` if it fails.
    fn run(environment: &Environment, repo: &TestRepo, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new("git");
        environment.apply_alone(&mut command);
        command.arg("-C").arg(repo.path()).args(args);
        let output = crate::spawn::output(&mut command).unwrap();
        if output.status.success() {
            Ok(String::from_utf8(output.stdout).unwrap())
        } else {
            Err(stderr_of(&output))
        }
    }

    #[track_caller]
    fn assert_refused(environment: &Environment, repo: &TestRepo, to: &str) {
        let error = run(environment, repo, &["push", to, "main"]).unwrap_err();
        assert!(error.contains(REFUSED), "{to}: {error}");
        assert!(!error.contains("ssh was started"), "{to}: {error}");
    }

    #[track_caller]
    fn assert_fetched_from_far(environment: &Environment, repo: &TestRepo, from: &str) {
        let fetched = run(environment, repo, &["fetch", from]).unwrap_err();
        assert!(fetched.contains("ssh was started"), "{from}: {fetched}");
    }

    #[test]
    fn a_push_to_another_machine_is_refused_and_a_fetch_is_not() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            repo.git(&["remote", "add", "origin", "git@example.com:me/app.git"]);
            let environment = environment(reads, &home, &repo, &[]);
            // One that was not there when the agent started.
            repo.git(&["remote", "add", "later", "ssh://example.com/me/app"]);

            for to in [
                "origin",
                "later",
                "git@example.com:me/app.git",
                "https://example.com/you/other",
            ] {
                assert_refused(&environment, &repo, to);
            }
            assert_fetched_from_far(&environment, &repo, "origin");
        }
    }

    #[test]
    fn a_push_to_a_local_repository_works_however_it_is_named() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            let local = home.path().join("local.git").display().to_string();
            let file = format!("file://{local}");
            repo.git(&["remote", "add", "origin", &local]);
            let environment = environment(reads, &home, &repo, &[]);

            for (index, to) in ["origin", &local, "../local.git", &file].iter().enumerate() {
                let branch = format!("main:branch-{index}");
                run(&environment, &repo, &["push", to, &branch]).unwrap();
                git(
                    Path::new(&local),
                    &["rev-parse", &format!("branch-{index}")],
                );
            }
        }
    }

    #[test]
    fn a_pushurl_is_replaced_unless_it_is_local() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            let push_urls = [
                ("far", "git@example.com:me/app.git"),
                ("near", "../local.git"),
                ("both", "../local.git"),
            ];
            for (name, address) in push_urls {
                repo.git(&["remote", "add", name, "https://example.com/me/app"]);
                repo.git(&["remote", "set-url", "--push", name, address]);
            }
            let far = "ssh://example.com/me/app";
            repo.git(&["remote", "set-url", "--push", "--add", "both", far]);
            let environment = environment(reads, &home, &repo, &[]);

            assert_refused(&environment, &repo, "far");
            run(&environment, &repo, &["push", "near", "main:near"]).unwrap();
            assert_refused(&environment, &repo, "both");
            // The local one of the two gets it, unless Git ends before it.
            let expected = if takes_back(reads, &repo) {
                "main\nnear"
            } else {
                "near"
            };
            let local = home.path().join("local.git");
            let branches = git(&local, &["branch", "--format=%(refname:short)"]);
            assert_eq!(branches, expected, "{reads:?}");
        }
    }

    #[test]
    fn a_rule_of_the_user_for_pushes_does_not_get_around_it() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            let address = "https://example.com/me/app.git";
            repo.git(&["remote", "add", "origin", address]);
            let by_ssh = "url.git@example.com:.pushInsteadOf";
            repo.git(&["config", by_ssh, "https://example.com/"]);
            let environment = environment(reads, &home, &repo, &[]);

            for to in ["origin", address, "https://example.com/me/app"] {
                assert_refused(&environment, &repo, to);
            }
        }
    }

    #[test]
    fn a_rule_for_the_whole_address_does_not_get_around_it_if_the_remote_is_named() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            let address = "https://example.com/me/app.git";
            repo.git(&["remote", "add", "origin", address]);
            repo.git(&["config", "url.ssh://example.com/.pushInsteadOf", address]);
            let environment = environment(reads, &home, &repo, &[]);

            assert_refused(&environment, &repo, "origin");
        }
    }

    /// Many people list the address of the fetch as a `pushurl` too, to push to two places, or
    /// push to a fork that is also a remote of its own.
    #[test]
    fn a_fetch_from_an_address_that_is_also_a_pushurl_works() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            let address = "git@example.com:me/app.git";
            repo.git(&["remote", "add", "origin", address]);
            repo.git(&["remote", "set-url", "--push", "origin", address]);
            repo.git(&["remote", "add", "fork", address]);
            let environment = environment(reads, &home, &repo, &[]);

            for name in ["origin", "fork"] {
                assert_refused(&environment, &repo, name);
                assert_fetched_from_far(&environment, &repo, name);
            }
        }
    }

    #[test]
    fn a_pushurl_that_the_agent_adds_to_a_remote_gets_no_push() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            repo.git(&["remote", "add", "origin", "git@example.com:me/app.git"]);
            let environment = environment(reads, &home, &repo, &[]);
            let other = "ssh://example.com/me/app";
            repo.git(&["remote", "set-url", "--push", "origin", other]);

            assert_refused(&environment, &repo, "origin");
        }
    }

    /// Git before 2.46 pushes to the first address all the same.
    #[test]
    fn an_address_that_the_user_took_back_gets_no_push() {
        for option in ["url", "pushurl"] {
            let home = TempHome::new();
            let repo = repository(&home);
            repo.git(&["remote", "add", "two", "../local.git"]);
            let key = format!("remote.two.{option}");
            let far = "https://example.com/me/app.git";
            for address in [far, "", "../local.git"] {
                repo.git(&["config", "--add", &key, address]);
            }
            // It would win over the rule for every address.
            repo.git(&["config", "url.git@example.com:.pushInsteadOf", "https://"]);
            let environment = environment(Reads::AsInstalled, &home, &repo, &[]);

            let pushed = run(&environment, &repo, &["push", "two", "main"]);

            if takes_back(Reads::AsInstalled, &repo) {
                pushed.unwrap();
                let first = fs::read_to_string(first(&home)).unwrap();
                assert_eq!(first.contains(NOWHERE), option == "pushurl", "{first}");
            } else {
                assert!(pushed.unwrap_err().contains(REFUSED), "{option}");
            }
            assert_refused(&environment, &repo, far);
        }
    }

    #[test]
    fn the_configuration_of_the_system_stays_unless_the_user_leaves_it_out() {
        let home = TempHome::new();
        let repo = repository(&home);
        repo.git(&["config", r#"remote.a"b\c.pushurl"#, "git@example.com:app"]);
        let dir = home.path().join(r#"a "b\c"#);
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("system"),
            "[include]\n\tpath = more\n[user]\n\tname = me\n",
        )
        .unwrap();
        fs::write(dir.join("more"), "[user]\n\temail = me@example.com\n").unwrap();
        let system = dir.join("system").display().to_string();
        for (is_left_out, name) in [("0", "me\n"), ("1", "")] {
            let variables = [
                ("GIT_CONFIG_SYSTEM", system.as_str()),
                ("GIT_CONFIG_NOSYSTEM", is_left_out),
            ];

            let environment = environment(Reads::AsInstalled, &home, &repo, &variables);

            let read = |name| run(&environment, &repo, &["config", name]).unwrap_or_default();
            assert_eq!(read("user.name"), name);
            assert_eq!(read("user.email").is_empty(), name.is_empty());
            assert_refused(&environment, &repo, r#"a"b\c"#);
        }
    }

    #[test]
    fn an_agent_does_not_start_if_its_git_could_push_or_the_file_cannot_be_written() {
        let home = TempHome::new();
        let repo = repository(&home);
        let address = "https://me:secret@example.com/me/app.git";
        repo.git(&["remote", "add", "origin", address]);
        // As Git before 2.31, which knows none of these variables.
        let script = "unset GIT_CONFIG_COUNT GIT_CONFIG_SYSTEM\nexec git \"$@\"\n";
        let (name, path) = other_git(&home, script);

        let refused = without_push(&before(&[(name, &path)]), repo.path(), &first(&home));

        assert_eq!(
            refused.unwrap_err().to_string(),
            "the agent was not started, because its Git could push to \
             https://example.com/me/app.git before the checks; install Git 2.43 or later"
        );

        let below_a_file = repo.path().join("file/gitconfig");
        let failed = without_push(&before(&[]), repo.path(), &below_a_file).unwrap_err();
        assert!(
            failed.to_string().starts_with("could not write "),
            "{failed}"
        );
    }

    #[test]
    fn a_push_ends_at_the_address_of_nook_and_reaches_what_is_before_it() {
        let listed = format!(
            "a\tgit@example.com:fetched (fetch)\n\
             a\tgit@example.com:before (push)\n\
             a\t (push)\n\
             a\t/local (push)\n\
             a\t{NOWHERE} (push)\n\
             a\tgit@example.com:after (push)\n\
             b\tgit@example.com:other (push)\n\
             c\n"
        );
        let reached = ["git@example.com:before", "git@example.com:other"];
        assert_eq!(pushed_elsewhere(&listed), reached);
    }

    #[test]
    fn the_options_that_are_there_already_stay() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            let variables = [
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "remote.mine.url"),
                ("GIT_CONFIG_VALUE_0", "git@example.com:me/app.git"),
            ];
            let environment = environment(reads, &home, &repo, &variables);

            let url = run(&environment, &repo, &["config", "remote.mine.url"]);
            assert_eq!(url.unwrap(), "git@example.com:me/app.git\n");
            assert_refused(&environment, &repo, "mine");
        }
    }
}
