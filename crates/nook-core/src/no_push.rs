//! Keeping the Git of an agent from pushing.
//!
//! Git takes options from variables, which every script that the agent starts inherits. Nook
//! uses them to change the address of a push into one that cannot exist. The address of a
//! fetch stays, and so does a local one, because tests push to local repositories.
//!
//! Git puts [`NOWHERE`] in front of an address that begins with a prefix, and the longest
//! prefix wins. The empty one is for every address, also of a remote that the agent adds. It
//! loses against a `pushInsteadOf` of the user, and it does not apply to a `pushurl`. So the
//! remotes that are there when the agent starts also get entries of their own.
//!
//! This is no boundary: an agent can remove the variables.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use crate::Error;
use crate::environment::Environment;
use crate::git::{Git, Hooks};

/// Where a push goes instead. It cannot exist, because `/dev/null` is no directory, and Git
/// prints it when the push fails.
const NOWHERE: &str =
    "/dev/null/An agent cannot push. End your work, and Nook pushes it after the checks passed./";

/// How an address begins that is on this machine.
const LOCAL: [&str; 3] = ["/", ".", "file://"];

/// How many options the environment sets. Without it, Git reads none of them.
pub(crate) const COUNT: &str = "GIT_CONFIG_COUNT";

/// The addresses of a remote.
#[derive(Debug, Default)]
struct Remote {
    urls: Vec<String>,
    /// Where pushes go instead, if there are any.
    push_urls: Vec<String>,
}

/// `environment` for an agent in `worktree`, in which Git does not push to another machine.
/// The options that `environment` already gives to Git stay.
///
/// # Errors
///
/// Fails if Git cannot read its configuration there.
pub(crate) fn without_push(
    environment: &Environment,
    worktree: &Path,
) -> Result<Environment, Error> {
    let options = options(&remotes(environment, worktree)?);
    let count = environment.variables().get(OsStr::new(COUNT));
    // Git takes an empty one for 0, and has just refused any other that is not a number.
    let first = count.and_then(|count| count.to_str()?.trim().parse().ok());
    let first: usize = first.unwrap_or(0);
    let mut added = BTreeMap::from([(COUNT.to_owned(), (first + options.len()).to_string())]);
    for (index, (key, value)) in (first..).zip(options) {
        added.insert(format!("GIT_CONFIG_KEY_{index}"), key);
        added.insert(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    Ok(environment.with_overrides(&added))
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
        let addresses = if option == "pushurl" {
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
        let addresses = remote.urls.iter().chain(&remote.push_urls);
        for address in addresses.filter(|address| !is_local(address)) {
            // The agent may write the address out, with or without the end.
            let address = address.strip_suffix(".git").unwrap_or(address);
            options.push(instead_of(NOWHERE, address));
        }
        let pushed_to = if remote.push_urls.is_empty() {
            &remote.urls
        } else {
            &remote.push_urls
        };
        if pushed_to.iter().all(|address| is_local(address)) {
            continue;
        }
        let key = format!("remote.{name}.pushurl");
        // Git would push to those of the configuration as well if they were not taken back.
        options.push((key.clone(), String::new()));
        options.extend(pushed_to.iter().map(|address| {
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
    use std::path::Path;
    use std::process::Command;

    use nook_test_support::{TempHome, TestRepo, git, isolate_git, stderr_of};

    use super::without_push;
    use crate::environment::Environment;

    const REFUSED: &str =
        "An agent cannot push. End your work, and Nook pushes it after the checks passed.";

    /// A repository with a commit, next to the empty repository `local.git`.
    fn repository(home: &TempHome) -> TestRepo {
        git(home.path(), &["init", "-q", "--bare", "local.git"]);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("a commit");
        repo
    }

    /// The environment of an agent whose daemon has `variables`, and in which `ssh` fails
    /// with the text `ssh was started`.
    fn environment(repo: &Path, variables: &[(&str, &str)]) -> Environment {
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
        let environment = isolated.chain(others).chain(given).collect();
        without_push(&environment, repo).unwrap()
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

    #[test]
    fn a_push_to_another_machine_is_refused_and_a_fetch_is_not() {
        let home = TempHome::new();
        let repo = repository(&home);
        repo.git(&["remote", "add", "origin", "git@example.com:me/app.git"]);
        let environment = environment(repo.path(), &[]);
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

        let fetched = run(&environment, &repo, &["fetch", "origin"]).unwrap_err();
        assert!(fetched.contains("ssh was started"), "{fetched}");
    }

    #[test]
    fn a_push_to_a_local_repository_works_however_it_is_named() {
        let home = TempHome::new();
        let repo = repository(&home);
        let local = home.path().join("local.git").display().to_string();
        let file = format!("file://{local}");
        repo.git(&["remote", "add", "origin", &local]);
        let environment = environment(repo.path(), &[]);

        for (index, to) in ["origin", &local, "../local.git", &file].iter().enumerate() {
            let branch = format!("main:branch-{index}");
            run(&environment, &repo, &["push", to, &branch]).unwrap();
            git(
                Path::new(&local),
                &["rev-parse", &format!("branch-{index}")],
            );
        }
    }

    #[test]
    fn a_pushurl_is_replaced_unless_it_is_local() {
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
        let environment = environment(repo.path(), &[]);

        assert_refused(&environment, &repo, "far");
        run(&environment, &repo, &["push", "near", "main:near"]).unwrap();
        // The local one of the two gets it.
        assert_refused(&environment, &repo, "both");
        let local = home.path().join("local.git");
        let branches = git(&local, &["branch", "--format=%(refname:short)"]);
        assert_eq!(branches, "main\nnear");
    }

    #[test]
    fn a_rule_of_the_user_for_pushes_does_not_get_around_it() {
        let home = TempHome::new();
        let repo = repository(&home);
        let address = "https://example.com/me/app.git";
        repo.git(&["remote", "add", "origin", address]);
        let by_ssh = "url.git@example.com:.pushInsteadOf";
        repo.git(&["config", by_ssh, "https://example.com/"]);
        let environment = environment(repo.path(), &[]);

        for to in ["origin", address, "https://example.com/me/app"] {
            assert_refused(&environment, &repo, to);
        }
    }

    #[test]
    fn the_options_that_are_there_already_stay() {
        let home = TempHome::new();
        let repo = repository(&home);
        let variables = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "remote.mine.url"),
            ("GIT_CONFIG_VALUE_0", "git@example.com:me/app.git"),
        ];
        let environment = environment(repo.path(), &variables);

        let url = run(&environment, &repo, &["config", "remote.mine.url"]);
        assert_eq!(url.unwrap(), "git@example.com:me/app.git\n");
        assert_refused(&environment, &repo, "mine");
    }
}
