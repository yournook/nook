//! Keeping the Git of an agent from pushing.
//!
//! Git takes options from variables, which every script that the agent starts inherits. Nook
//! uses them to change the address of a push into one that cannot exist. The address of a
//! fetch stays, and so does a local one, because tests push to local repositories.
//!
//! Git puts [`NOWHERE`] in front of an address that begins with a prefix, and the longest
//! prefix wins. The empty one is for every address, also of a remote that the agent adds. The
//! prefix of a `pushInsteadOf` of the user gets [`NOWHERE`] too, unless the rule leads to this
//! machine: that one Git follows by itself. An `insteadOf` is never followed, also one to this
//! machine, because Git looks at it only where no rule for pushes matches.
//!
//! None of this applies to a `pushurl`. So the remotes that push to another machine when the
//! agent starts also get [`NOWHERE`] as their `pushurl`. Which ones do is what Git says, because
//! only Git knows all of its rules.
//!
//! The options are for every repository in which the agent starts Git, and there Git can have
//! other rules, or a remote of the same name. So Nook never gives it a real address or repeats a
//! rule of the user: what is too much in another repository is a refusal, and no wrong place.
//!
//! Git pushes to each `pushurl` in their order, and ends at the first one that does not exist.
//! The variables come after the configuration of the repository, and only Git since 2.46 lets
//! an empty `pushurl` take back those before it. So [`NOWHERE`] also comes before all others, in
//! a file that Git reads in the place of the configuration of the system, which it includes.
//!
//! A script can lose one of the two, so each has the refusals together with the exemptions for
//! local addresses:
//!
//! - With both, all of the above holds.
//! - Only the file is left if a script sets a `GIT_CONFIG_COUNT` of its own, and on the other side
//!   of a local push, where Git drops the variables. All of the above holds, except that an empty
//!   `pushurl` of the user takes back that of Nook since Git 2.46.
//! - Only the variables are left if a script sets `GIT_CONFIG_NOSYSTEM`, or a `GIT_CONFIG_SYSTEM`
//!   of its own. Then Git has read the rules of the user first, and of two for the same prefix the
//!   first one wins. So a `pushInsteadOf` to another machine is followed, but not for an address
//!   of a remote that was there at the start, unless the rule is for all of that address, or a
//!   password is in it. And before Git 2.46, a `pushurl` of the user is pushed to before that of
//!   Nook.
//!
//! This is no boundary: an agent can remove the variables, and a script can lose both.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::environment::Environment;
use crate::error::describe;
use crate::git::{Git, Hooks, ensure_new_enough, without_logins};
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

/// A rule of the user: `url.<base>.insteadOf` or `url.<base>.pushInsteadOf`.
#[derive(Debug)]
struct Rule {
    /// What an address gets as its new beginning.
    base: String,
    /// How an address has to begin.
    prefix: String,
    /// Whether it is a `pushInsteadOf`.
    is_for_pushes: bool,
}

/// What Git reads before the configuration of the user.
#[derive(Debug)]
enum BeforeUser {
    /// This configuration of the system.
    System(PathBuf),
    /// Only a file that no variable names, such as the one that the Git of Apple has in Xcode.
    Unnamed,
    /// Nothing, for example because the user set `GIT_CONFIG_NOSYSTEM`.
    Nothing,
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
    let read = || {
        let before = before_user(environment, worktree)?;
        let rules = rules(environment, worktree)?;
        let for_addresses = for_addresses(&rules);
        let options = { for_addresses.iter() }.map(|(base, prefix)| instead_of(base, prefix));
        let mut options: Vec<_> = options.collect();
        let refused = refused(environment, worktree, &options)?;
        // Not in the file, which does not need them.
        let known = known(environment, worktree, &rules)?;
        options.extend(known.iter().map(|address| instead_of(NOWHERE, address)));
        options.extend(for_remotes(&refused));
        Ok((first_file(&for_addresses, &refused, &before), options))
    };
    // An old Git does not know some of the options.
    let (text, options) =
        read().map_err(|error| ensure_new_enough(Some(environment)).err().unwrap_or(error))?;
    private::create_parent(first)
        .and_then(|()| private::replace(first, &text))
        .map_err(|error| Error::failed(format!("could not write {}", first.display()), error))?;

    let changed = with_options(&with_first(environment, first), options);
    let listed = Git::new(Hooks::Off, Some(&changed), worktree).args(["remote", "-v"]);
    let listed = listed.text()?;
    let elsewhere = pushed_elsewhere(&listed);
    if elsewhere.is_empty() {
        return Ok(changed);
    }
    let why = match ensure_new_enough(Some(environment)) {
        Err(error) => describe(&error),
        Ok(()) => "a rule `url.<address>.insteadOf` in the configuration of Git sends pushes \
                   there; `git config --show-origin --get-regexp ^url` shows where it is"
            .to_owned(),
    };
    Err(Error::other(format!(
        "the agent was not started, because its Git could push to {} before the checks: {why}",
        without_logins(&elsewhere.join(", "))
    )))
}

/// Each address in `listed`, the output of `git remote -v`, to which a remote pushes, after the
/// name of the remote. Git before 2.46 lists an empty one too, and cannot push to it.
fn pushes(listed: &str) -> impl Iterator<Item = (&str, &str)> {
    let pushes = listed
        .lines()
        .filter_map(|line| line.strip_suffix(" (push)"));
    let pushes = pushes.filter_map(|push| push.split_once('\t'));
    pushes.filter(|(_, address)| !address.is_empty())
}

/// The addresses on other machines that a push to a remote reaches, if `listed` is the output of
/// `git remote -v`.
fn pushed_elsewhere(listed: &str) -> Vec<&str> {
    // The remote whose pushes have ended.
    let mut ended = None;
    let addresses = pushes(listed).filter_map(|(name, address)| {
        if address.starts_with(NOWHERE) {
            ended = Some(name);
        }
        (ended != Some(name) && !is_local(address)).then_some(address)
    });
    addresses.collect()
}

/// `environment` in which Git reads `first` before all others.
fn with_first(environment: &Environment, first: &Path) -> Environment {
    environment.with_overrides(&BTreeMap::from([
        (SYSTEM.to_owned(), first.display().to_string()),
        // Else Git does not read `first`. If the user leaves out the configuration of the
        // system with this, `first` does not include it. But the Git of Apple then also reads
        // its file in Xcode again, of which `first` takes back only the keychain, and the name
        // of the branch in a new repository stays.
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "0".to_owned()),
    ]))
}

/// `environment` in which Git has `options` after those that it has already.
fn with_options(environment: &Environment, options: Vec<(String, String)>) -> Environment {
    let count = environment.variables().get(OsStr::new(COUNT));
    // Git takes an empty one for 0, and has just refused any other that is not a number.
    let start = count.and_then(|count| count.to_str()?.trim().parse().ok());
    let start: usize = start.unwrap_or(0);
    let count = (start + options.len()).to_string();
    let mut added = BTreeMap::from([(COUNT.to_owned(), count)]);
    for (index, (key, value)) in (start..).zip(options) {
        added.insert(format!("GIT_CONFIG_KEY_{index}"), key);
        added.insert(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    environment.with_overrides(&added)
}

/// What Git reads in `environment` before the configuration of the user.
fn before_user(environment: &Environment, worktree: &Path) -> Result<BeforeUser, Error> {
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
    let system = entries.iter().find_map(|[scope, origin, _]| {
        let file = origin.strip_prefix("file:")?;
        (scope == "system").then(|| worktree.join(file))
    });
    // Git does not say what the file of Apple is.
    let has_unnamed = entries.iter().any(|[scope, ..]| scope == "unknown");
    Ok(match system {
        Some(system) => BeforeUser::System(system),
        None if has_unnamed => BeforeUser::Unnamed,
        None => BeforeUser::Nothing,
    })
}

/// What Git reads first: the rules `for_addresses`, a `pushurl` for each of the remotes `refused`,
/// and then what it read `before`.
fn first_file(
    for_addresses: &[(&str, String)],
    refused: &BTreeSet<String>,
    before: &BeforeUser,
) -> Vec<u8> {
    let quoted =
        |text: &str| { text.replace('\\', r"\\").replace('"', "\\\"") }.replace('\n', r"\n");
    let mut text = String::new();
    // Of two rules for the same beginning, the one wins whose new address Git has read first. The
    // first one here has NOWHERE, so all with it win over those of the user.
    for (base, prefix) in for_addresses {
        let prefix = quoted(prefix);
        text.extend([
            "[url \"",
            base,
            "\"]\n\tpushInsteadOf = \"",
            &prefix,
            "\"\n",
        ]);
    }
    for name in refused {
        let name = quoted(name);
        text.extend(["[remote \"", &name, "\"]\n\tpushurl = \"", NOWHERE, "\"\n"]);
    }
    match before {
        BeforeUser::System(system) => {
            let system = quoted(&system.display().to_string());
            text.extend(["[include]\n\tpath = \"", &system, "\"\n"]);
        }
        BeforeUser::Unnamed => {}
        // An empty one takes back those before it, in every version of Git.
        BeforeUser::Nothing => text.push_str("[credential]\n\thelper =\n"),
    }
    text.into_bytes()
}

/// The options in the configuration of Git whose names match `names`, each with its value, or
/// `None` for one that is not UTF-8.
fn configured(
    environment: &Environment,
    worktree: &Path,
    names: &str,
) -> Result<Vec<Option<(String, String)>>, Error> {
    let found = Git::new(Hooks::Off, Some(environment), worktree)
        .args(["config", "--null", "--get-regexp", names])
        .find()?
        .unwrap_or_default();
    let options = found.split(|byte| *byte == 0).filter_map(|entry| {
        let Ok(entry) = str::from_utf8(entry) else {
            return Some(None);
        };
        // An option without a value has no line for it.
        let (name, value) = entry.split_once('\n')?;
        Some(Some((name.to_owned(), value.to_owned())))
    });
    Ok(options.collect())
}

/// The rules of the user that change the beginning of an address.
fn rules(environment: &Environment, worktree: &Path) -> Result<Vec<Rule>, Error> {
    let options = configured(
        environment,
        worktree,
        r"^url\..*\.(insteadof|pushinsteadof)$",
    )?;
    let options: Option<Vec<_>> = options.into_iter().collect();
    let options = options.ok_or_else(|| {
        Error::other(
            "the agent was not started, because a rule `url.<address>.insteadOf` or \
             `pushInsteadOf` in the configuration of Git is not UTF-8, so Nook cannot keep a push \
             from following it; `git config --show-origin --get-regexp ^url` shows where it is",
        )
    })?;
    let rules = options.into_iter().filter_map(|(name, prefix)| {
        let (base, kind) = name.strip_prefix("url.")?.rsplit_once('.')?;
        Some(Rule {
            base: base.to_owned(),
            prefix,
            is_for_pushes: kind == "pushinsteadof",
        })
    });
    Ok(rules.collect())
}

/// Whether `rule`, the one of `rules` for pushes, stays without a refusal: it leads to this
/// machine, and Git follows it by itself.
fn stays(rule: &Rule, rules: &[Rule]) -> bool {
    // Git takes the first of two rules for the same beginning, by when it read the new address.
    // Those in LOCAL are new addresses of Nook too, which are first, so they would win.
    let wins_by_nook = LOCAL.contains(&rule.base.as_str())
        && rules.iter().any(|other| {
            other.is_for_pushes && other.prefix == rule.prefix && other.base != rule.base
        });
    is_local(&rule.base) && !wins_by_nook
}

/// The rules of Nook for the addresses of pushes, whatever the remote is: a new beginning, and the
/// one that it replaces. None has an address of the user, because they are for other repositories
/// too, and there Git may send the push elsewhere.
fn for_addresses(rules: &[Rule]) -> Vec<(&'static str, String)> {
    let mut nooks = vec![(NOWHERE, String::new())];
    for local in LOCAL {
        // Else Nook's rule for `local` would win over the shorter one of the user.
        if !rules.iter().any(|rule| local.starts_with(&rule.prefix)) {
            nooks.push((local, local.to_owned()));
        }
    }
    for rule in rules {
        let is_refused = if rule.is_for_pushes {
            !stays(rule, rules)
        } else {
            // The rule for every address is enough, and Git can still follow a `pushInsteadOf`
            // to this machine. But a local address would win with its exemption, and Git may
            // send the push elsewhere, also in a repository without that `pushInsteadOf`.
            is_local(&rule.prefix)
        };
        if is_refused {
            nooks.push((NOWHERE, rule.prefix.clone()));
        }
    }
    nooks
}

/// The addresses of the remotes in `worktree`, as they are written and as `git remote -v` shows
/// them, each with and without its end, that one of `rules` sends to another machine. Without the
/// file, that rule wins over the one of Nook for the same beginning, but not over one for the whole
/// address. Whatever else begins with the address is refused with the file too, unless a longer
/// rule for pushes to this machine matches.
fn known(
    environment: &Environment,
    worktree: &Path,
    rules: &[Rule],
) -> Result<BTreeSet<String>, Error> {
    let written = configured(environment, worktree, r"^remote\..*\.(url|pushurl)$")?;
    let mut addresses = BTreeSet::new();
    for (_, address) in written.into_iter().flatten() {
        let changed = rules.iter().filter_map(|rule| {
            let rest = address.strip_prefix(&rule.prefix)?;
            Some(format!("{}{rest}", rule.base))
        });
        addresses.extend(changed);
        addresses.insert(address);
    }
    let without_end = addresses.iter().filter_map(|it| it.strip_suffix(".git"));
    let without_end: Vec<_> = without_end.map(str::to_owned).collect();
    addresses.extend(without_end);

    let is_refused = |address: &str| {
        let matching = rules
            .iter()
            .filter(|rule| rule.is_for_pushes && address.starts_with(&rule.prefix));
        let longest = matching.clone().map(|rule| rule.prefix.len()).max();
        // Of two for the same beginning, Git may take either.
        matching
            .filter(|rule| Some(rule.prefix.len()) == longest)
            .any(|rule| !stays(rule, rules))
    };
    // Tests and reports of crashes print the variables.
    addresses.retain(|address| !has_secret(address) && is_refused(address));
    Ok(addresses)
}

/// Whether `address` can have a password or a token in it. The user of SSH is neither.
fn has_secret(address: &str) -> bool {
    !address.starts_with("ssh://") && without_logins(address) != address
}

/// The option that changes the beginning `prefix` of an address into `base` for a push.
fn instead_of(base: &str, prefix: &str) -> (String, String) {
    (format!("url.{base}.pushInsteadOf"), prefix.to_owned())
}

/// The names of the remotes in `worktree` that get no push at all: those that push to another
/// machine, and those that would push to one more address with the options `for_addresses`. If a
/// rule for pushes matches one address of a remote, Git pushes to no other one of it, and those of
/// Nook match them all.
fn refused(
    environment: &Environment,
    worktree: &Path,
    for_addresses: &[(String, String)],
) -> Result<BTreeSet<String>, Error> {
    let listed = |environment: &Environment| {
        let git = Git::new(Hooks::Off, Some(environment), worktree);
        git.args(["remote", "-v"]).text()
    };
    let by_git = listed(environment)?;
    let by_git: BTreeSet<_> = pushes(&by_git).collect();
    let by_nook = listed(&with_options(environment, for_addresses.to_vec()))?;
    let added =
        { pushes(&by_nook) }.filter(|push| !push.1.starts_with(NOWHERE) && !by_git.contains(push));
    let far = { by_git.iter().copied() }.filter(|(_, address)| !is_local(address));
    Ok(far.chain(added).map(|(name, _)| name.to_owned()).collect())
}

/// The options that keep the remotes `refused` from pushing, each with its value.
fn for_remotes(refused: &BTreeSet<String>) -> impl Iterator<Item = (String, String)> {
    refused.iter().flat_map(|name| {
        let key = format!("remote.{name}.pushurl");
        // Since 2.46, an empty one of the user takes back the one in the first file, and this one
        // takes back those of the user.
        [(key.clone(), String::new()), (key, NOWHERE.to_owned())]
    })
}

fn is_local(address: &str) -> bool {
    LOCAL.iter().any(|local| address.starts_with(local))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use nook_test_support::{
        TempHome, TestRepo, git, isolate_git, stderr_of, test_is_there, write_executable,
    };

    use super::{NOWHERE, is_local, pushed_elsewhere, pushes, without_push};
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
    {test_is_there} || exit 1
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
        let script = script.replace("{test_is_there}", &test_is_there());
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
    fn takes_back(repo: &TestRepo) -> bool {
        let options = ["/before", "", "/after"].map(|url| format!("remote.a.pushurl={url}"));
        let mut args: Vec<_> = options.iter().flat_map(|option| ["-c", option]).collect();
        args.extend(["remote", "-v"]);
        !repo.git(&args).contains("/before")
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

            // The remote gets nothing of Nook, so the agent can change it.
            git(home.path(), &["init", "-q", "--bare", "other.git"]);
            repo.git(&["remote", "set-url", "origin", "../other.git"]);
            run(&environment, &repo, &["push", "origin", "main"]).unwrap();
            git(&home.path().join("other.git"), &["rev-parse", "main"]);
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
            let all = ["remote", "get-url", "--push", "--all", "near"];
            let near = run(&environment, &repo, &all).unwrap();
            assert_eq!(near, "../local.git\n", "it is pushed to once");
            assert_refused(&environment, &repo, "both");
            // Not even the local one of the two gets it.
            let local = home.path().join("local.git");
            let branches = git(&local, &["branch", "--format=%(refname:short)"]);
            assert_eq!(branches, "near", "{reads:?}");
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
    fn a_rule_for_the_whole_address_does_not_get_around_it() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            let address = "https://example.com/me/app.git";
            repo.git(&["remote", "add", "origin", address]);
            repo.git(&["config", "url.ssh://example.com/.pushInsteadOf", address]);
            let environment = environment(reads, &home, &repo, &[]);

            for to in ["origin", address] {
                assert_refused(&environment, &repo, to);
            }
        }
    }

    /// Such as a mirror on this machine for fetches.
    #[test]
    fn a_local_address_that_a_rule_sends_to_another_machine_gets_no_push() {
        let local_rule = "/mirror/";
        for reads in BOTH {
            for (option, rule) in [
                ("url", "pushInsteadOf"),
                ("url", "insteadOf"),
                ("pushurl", "insteadOf"),
            ] {
                let home = TempHome::new();
                let repo = repository(&home);
                repo.git(&["remote", "add", "origin", "/mirror/app.git"]);
                if option == "pushurl" {
                    repo.git(&["remote", "set-url", "origin", "../local.git"]);
                    repo.git(&["config", "remote.origin.pushurl", "/mirror/app.git"]);
                }
                let rule = format!("url.git@example.com:.{rule}");
                repo.git(&["config", &rule, local_rule]);
                let pushed = repo.git(&["remote", "get-url", "--push", "origin"]);
                assert_eq!(pushed, "git@example.com:app.git", "{option}");

                let environment = environment(reads, &home, &repo, &[]);

                // The last one is of no remote.
                for to in ["origin", "/mirror/app.git", "/mirror/other.git"] {
                    assert_refused(&environment, &repo, to);
                }
                run(&environment, &repo, &["push", "../local.git", "main"]).unwrap();
            }
        }
    }

    /// Written out, it is still that of a local repository.
    #[test]
    fn the_local_address_of_a_remote_that_pushes_elsewhere_gets_a_push_by_itself() {
        for reads in BOTH {
            // The other address takes its place for a push, or is a second one.
            for option in ["--push", "--add"] {
                let home = TempHome::new();
                let repo = repository(&home);
                repo.git(&["remote", "add", "origin", "../local.git"]);
                let far = "git@example.com:me/app.git";
                repo.git(&["remote", "set-url", option, "origin", far]);
                let environment = environment(reads, &home, &repo, &[]);

                assert_refused(&environment, &repo, "origin");
                run(&environment, &repo, &["push", "../local.git", "main"]).unwrap();
            }
        }
    }

    /// Unless Git would follow the rule only without those of Nook.
    #[test]
    fn an_address_that_a_rule_sends_to_this_machine_gets_the_push_there() {
        const FAR: &str = "https://example.com/";
        const NEAR: &str = "/mirror/";
        for reads in BOTH {
            for (option, rule, from) in [
                ("url", "pushInsteadOf", FAR),
                ("url", "insteadOf", FAR),
                ("pushurl", "insteadOf", FAR),
                ("url", "pushInsteadOf", NEAR),
                ("url", "insteadOf", NEAR),
                ("pushurl", "insteadOf", NEAR),
            ] {
                let home = TempHome::new();
                let repo = repository(&home);
                let local = home.path().join("local.git");
                let address = format!("{from}local.git");
                repo.git(&["remote", "add", "origin", &address]);
                if option == "pushurl" {
                    repo.git(&["config", "remote.origin.pushurl", &address]);
                }
                let here = format!("url.{}/.{rule}", home.path().display());
                repo.git(&["config", &here, from]);
                let environment = environment(reads, &home, &repo, &[]);

                let is_for_pushes = rule == "pushInsteadOf";
                let mut arrived = vec![];
                for (to, branch, is_pushed) in [
                    ("origin", "main", is_for_pushes || option == "pushurl"),
                    (&address, "out", is_for_pushes),
                ] {
                    if is_pushed {
                        let branches = format!("main:{branch}");
                        run(&environment, &repo, &["push", to, &branches]).unwrap();
                        arrived.push(branch);
                    } else {
                        assert_refused(&environment, &repo, to);
                    }
                }
                let branches = git(&local, &["branch", "--format=%(refname:short)"]);
                assert_eq!(branches, arrived.join("\n"), "{option} {rule} {from}");
            }
        }
    }

    /// The other Git of these tests takes only an empty one in the variables for an address.
    #[test]
    fn an_empty_pushurl_of_the_user_does_not_take_back_that_of_nook() {
        let home = TempHome::new();
        let repo = repository(&home);
        let far = "ssh://example.com/me/app";
        repo.git(&["remote", "add", "origin", far]);
        for address in ["", "../local.git", far] {
            repo.git(&["config", "--add", "remote.origin.pushurl", address]);
        }
        let environment = environment(Reads::AsInstalled, &home, &repo, &[]);

        assert_refused(&environment, &repo, "origin");
        assert_eq!(git(&home.path().join("local.git"), &["branch"]), "");
    }

    /// Its tests may clone, and the remote of the clone is `origin` too.
    #[test]
    fn a_push_in_another_repository_never_reaches_a_remote_of_this_one() {
        for reads in BOTH {
            for is_by_rule in [true, false] {
                let home = TempHome::new();
                let repo = repository(&home);
                let local = home.path().join("local.git").display().to_string();
                if is_by_rule {
                    let address = "https://example.com/local.git";
                    repo.git(&["remote", "add", "origin", address]);
                    let here = format!("url.{}/.insteadOf", home.path().display());
                    repo.git(&["config", &here, "https://example.com/"]);
                } else {
                    repo.git(&["remote", "add", "origin", &local]);
                    for address in [&local, "git@example.com:me/app.git"] {
                        repo.git(&["config", "--add", "remote.origin.pushurl", address]);
                    }
                }
                let environment = environment(reads, &home, &repo, &[]);
                git(home.path(), &["init", "-q", "--bare", "other.git"]);
                let other = TestRepo::init(home.path().join("clone"));
                other.write("file", "x\n").commit("a commit");
                other.git(&["remote", "add", "origin", "../other.git"]);

                let pushed = run(&environment, &other, &["push", "origin", "main"]);

                assert_eq!(pushed.is_ok(), is_by_rule, "{pushed:?}");
                let branches = |name| git(&home.path().join(name), &["branch"]);
                assert_eq!(branches("local.git"), "");
                assert_eq!(branches("other.git").is_empty(), !is_by_rule);
            }
        }
    }

    #[test]
    fn a_rule_of_the_user_to_this_machine_counts_once_and_for_every_address() {
        for kind in ["pushInsteadOf", "insteadOf"] {
            let home = TempHome::new();
            git(home.path(), &["init", "-q", "--bare", "srv/mirror/app.git"]);
            let repo = repository(&home);
            let srv = home.path().join("srv").display().to_string();
            // Its result begins as the rule does.
            let rule = format!("url.{srv}/mirror/.{kind}");
            repo.git(&["config", &rule, &format!("{srv}/")]);
            let address = format!("{srv}/app.git");
            repo.git(&["remote", "add", "origin", &address]);
            let environment = environment(Reads::AsInstalled, &home, &repo, &[]);
            repo.git(&["remote", "add", "later", &address]);

            let is_for_pushes = kind == "pushInsteadOf";
            for (branch, to) in [("a", "origin"), ("b", "later"), ("c", &address)] {
                if is_for_pushes {
                    let branch = format!("main:{branch}");
                    run(&environment, &repo, &["push", to, &branch]).unwrap();
                } else {
                    assert_refused(&environment, &repo, to);
                }
            }
            let app = home.path().join("srv/mirror/app.git");
            let branches = git(&app, &["branch", "--format=%(refname:short)"]);
            assert_eq!(branches, if is_for_pushes { "a\nb\nc" } else { "" });
        }
    }

    /// A file with `text` that Git reads as the configuration of the user, as a variable.
    fn of_user(home: &TempHome, text: &str) -> (&'static str, String) {
        let file = home.path().join("of-user");
        fs::write(&file, text).unwrap();
        ("GIT_CONFIG_GLOBAL", file.display().to_string())
    }

    /// A rule that changes the beginning `prefix` of an address into `base`, in a file of Git.
    fn rule(base: &str, kind: &str, prefix: &str) -> String {
        format!("[url \"{base}\"]\n\t{kind} = \"{prefix}\"\n")
    }

    /// Git would follow the shorter one, because it is for pushes.
    #[test]
    fn a_longer_rule_to_this_machine_does_not_win_over_the_one_for_pushes() {
        let home = TempHome::new();
        let repo = repository(&home);
        git(home.path(), &["init", "-q", "--bare", "mirror/other.git"]);
        let mirror = format!("{}/mirror/", home.path().display());
        let rules = rule(&mirror, "insteadOf", "https://example.com/me/")
            + &rule("git@example.com:", "pushInsteadOf", "https://example.com/");
        let (name, file) = of_user(&home, &rules);
        let environment = environment(Reads::AsInstalled, &home, &repo, &[(name, &file)]);
        let address = "https://example.com/me/other.git";
        repo.git(&["remote", "add", "later", address]);

        for to in ["later", address] {
            assert_refused(&environment, &repo, to);
        }
        assert_eq!(git(&home.path().join("mirror/other.git"), &["branch"]), "");
    }

    #[test]
    fn a_rule_of_this_repository_sends_no_push_of_another_one_to_this_machine() {
        for kind in ["insteadOf", "pushInsteadOf"] {
            let home = TempHome::new();
            let repo = repository(&home);
            git(home.path(), &["init", "-q", "--bare", "mirror/lib.git"]);
            let here = format!("url.{}/mirror/.{kind}", home.path().display());
            repo.git(&["config", &here, "https://example.com/me/"]);
            let environment = environment(Reads::AsInstalled, &home, &repo, &[]);
            let other = TestRepo::init(home.path().join("clone"));
            other.write("file", "x\n").commit("a commit");
            let address = "https://example.com/me/lib.git";
            other.git(&["remote", "add", "later", address]);

            for to in ["later", address] {
                assert_refused(&environment, &other, to);
            }
            assert_eq!(git(&home.path().join("mirror/lib.git"), &["branch"]), "");
        }
    }

    /// `environment` for a script with an option of its own, which takes the place of all others in
    /// the variables. Git drops them too before it starts the other side of a local push.
    fn with_only_the_file(environment: &Environment) -> Environment {
        environment.with_overrides(&BTreeMap::from(
            [
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "user.name"),
                ("GIT_CONFIG_VALUE_0", "me"),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned())),
        ))
    }

    /// `environment` for each script that reads no configuration of the system, or its own.
    fn with_only_the_variables(environment: &Environment) -> [Environment; 2] {
        [
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ]
        .map(|(name, value)| {
            environment.with_overrides(&BTreeMap::from([(name.to_owned(), value.to_owned())]))
        })
    }

    #[test]
    fn a_hook_of_a_local_repository_can_push_to_another_one() {
        let home = TempHome::new();
        let repo = repository(&home);
        git(home.path(), &["init", "-q", "--bare", "mirror.git"]);
        let hook = home.path().join("local.git/hooks/post-receive");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        // Git does not fail if this hook does.
        let script = "#!/bin/sh\ngit push ../mirror.git main\n\
                      git push ssh://example.com/me/app main 2>far\n";
        write_executable(&hook, script);
        let environment = environment(Reads::AsInstalled, &home, &repo, &[]);

        run(&environment, &repo, &["push", "../local.git", "main"]).unwrap();

        git(&home.path().join("mirror.git"), &["rev-parse", "main"]);
        let far = fs::read_to_string(home.path().join("local.git/far")).unwrap();
        assert!(far.contains(REFUSED), "{far}");
    }

    #[test]
    fn a_script_with_options_of_its_own_pushes_only_to_this_machine() {
        let home = TempHome::new();
        let repo = repository(&home);
        let far = "git@example.com:";
        // Each has to be written as Git reads it.
        let special = r#"https://example.com/a"b\c/"#;
        for (kind, prefix) in [
            ("pushInsteadOf", "https://example.com/"),
            ("pushInsteadOf", special),
            ("pushInsteadOf", "https://example.com/line\nbreak/"),
            ("insteadOf", "/mirror/"),
        ] {
            repo.git(&["config", "--add", &format!("url.{far}.{kind}"), prefix]);
        }
        let environment = environment(Reads::AsInstalled, &home, &repo, &[]);
        let environment = with_only_the_file(&environment);

        let special = format!("{special}app");
        for to in ["https://example.com/me/app", &special, "/mirror/app"] {
            assert_refused(&environment, &repo, to);
        }
        let local = home.path().join("local.git").display().to_string();
        let file = format!("file://{local}");
        for to in [&local, "../local.git", &file] {
            run(&environment, &repo, &["push", to, "main"]).unwrap();
        }
    }

    #[test]
    fn a_script_without_the_file_cannot_push_to_the_address_of_a_remote() {
        let home = TempHome::new();
        let repo = repository(&home);
        let here = format!("{}/", home.path().display());
        let rules = rule("git@example.com:", "pushInsteadOf", "https://example.com/")
            + &rule(&here, "pushInsteadOf", "https://example.com/here/");
        let (name, file) = of_user(&home, &rules);
        let app = "https://example.com/me/app.git";
        let fork = "https://example.com/you/app";
        let near = "https://example.com/here/local.git";
        repo.git(&["remote", "add", "origin", app]);
        repo.git(&["remote", "set-url", "--push", "origin", fork]);
        repo.git(&["remote", "add", "near", near]);
        repo.git(&["remote", "add", "local", "../local.git"]);
        let environment = environment(Reads::AsInstalled, &home, &repo, &[(name, &file)]);

        for environment in with_only_the_variables(&environment) {
            for to in [app, "https://example.com/me/app", fork] {
                assert_refused(&environment, &repo, to);
            }
            for to in [near, "near", "../local.git"] {
                run(&environment, &repo, &["push", to, "main"]).unwrap();
            }
        }
    }

    /// Git shows it after an `insteadOf`, for example with `git remote get-url`.
    #[test]
    fn a_script_without_the_file_cannot_push_to_the_address_that_git_shows() {
        let home = TempHome::new();
        let repo = repository(&home);
        let rules = rule("https://example.com/", "insteadOf", "short:")
            + &rule("git@example.com:", "pushInsteadOf", "https://example.com/");
        let (name, file) = of_user(&home, &rules);
        repo.git(&["remote", "add", "origin", "short:me/app.git"]);
        let environment = environment(Reads::AsInstalled, &home, &repo, &[(name, &file)]);

        for environment in with_only_the_variables(&environment) {
            let shown = run(&environment, &repo, &["remote", "get-url", "origin"]).unwrap();
            assert_eq!(shown.trim(), "https://example.com/me/app.git");
            for to in [shown.trim(), "https://example.com/me/app"] {
                assert_refused(&environment, &repo, to);
            }
        }
    }

    #[test]
    fn a_script_without_the_file_follows_neither_of_two_rules_for_one_beginning() {
        let address = "https://example.com/local.git";
        let home = TempHome::new();
        let here = format!("{}/", home.path().display());
        let [far, near] = ["git@example.com:", &here]
            .map(|base| rule(base, "pushInsteadOf", "https://example.com/"));
        // Git takes the first one.
        for rules in [format!("{far}{near}"), format!("{near}{far}")] {
            let home = TempHome::new();
            let repo = repository(&home);
            let (name, file) = of_user(&home, &rules);
            repo.git(&["remote", "add", "origin", address]);
            let environment = environment(Reads::AsInstalled, &home, &repo, &[(name, &file)]);
            for environment in with_only_the_variables(&environment) {
                assert_refused(&environment, &repo, address);
            }
        }
    }

    #[test]
    fn a_password_in_the_address_of_a_remote_is_in_no_variable() {
        let home = TempHome::new();
        let repo = repository(&home);
        let rules = rule("git@example.com:", "pushInsteadOf", "https://")
            + &rule("git@example.com:", "pushInsteadOf", "ssh://");
        let (name, file) = of_user(&home, &rules);
        for (remote, address) in [
            ("password", "https://me:secret@example.com/app.git"),
            ("token", "https://secret@example.com/app.git"),
            ("ssh", "ssh://me@example.com/app.git"),
        ] {
            repo.git(&["remote", "add", remote, address]);
        }
        let environment = environment(Reads::AsInstalled, &home, &repo, &[(name, &file)]);

        let values = environment.variables().values();
        let values: Vec<_> = values.map(|value| value.to_string_lossy()).collect();
        assert!(!values.iter().any(|value| value.contains("secret")));
        // Its user is no secret.
        assert!(
            values
                .iter()
                .any(|value| value == "ssh://me@example.com/app.git")
        );
        for remote in ["password", "token", "ssh"] {
            assert_refused(&environment, &repo, remote);
        }
    }

    /// As the documentation says for a mirror. Git looks at no `insteadOf` there.
    #[test]
    fn a_rule_for_fetches_does_not_refuse_the_pushes_to_a_mirror_on_this_machine() {
        for beginning in ["https://example.com/", "https://example.com/me/"] {
            let home = TempHome::new();
            let repo = repository(&home);
            git(home.path(), &["init", "-q", "--bare", "mirror/me/app.git"]);
            let mirror = format!("{}/mirror/", home.path().display());
            let rules = rule("git@example.com:", "insteadOf", beginning)
                + &rule(&mirror, "pushInsteadOf", "https://example.com/");
            let (name, file) = of_user(&home, &rules);
            let address = "https://example.com/me/app.git";
            repo.git(&["remote", "add", "origin", address]);
            let environment = environment(Reads::AsInstalled, &home, &repo, &[(name, &file)]);

            for (to, branch) in [("origin", "a"), (address, "b")] {
                let branches = format!("main:{branch}");
                run(&environment, &repo, &["push", to, &branches]).unwrap();
            }
            let app = home.path().join("mirror/me/app.git");
            let branches = git(&app, &["branch", "--format=%(refname:short)"]);
            assert_eq!(branches, "a\nb");
        }
    }

    /// Git takes the first of two rules for the same beginning, and reads `/` in the file of Nook.
    #[test]
    fn a_rule_to_the_root_wins_over_no_other_one_because_of_nook() {
        let address = "https://example.com";
        for (other, prefix, is_refused) in [
            ("pushInsteadOf", address, true),
            ("insteadOf", address, false),
            ("pushInsteadOf", "https://example.org", false),
        ] {
            let home = TempHome::new();
            let repo = repository(&home);
            let rules = rule("/mirror", other, prefix) + &rule("/", "pushInsteadOf", address);
            let (name, file) = of_user(&home, &rules);
            let environment = environment(Reads::AsInstalled, &home, &repo, &[(name, &file)]);

            let to = format!("{address}{}/local.git", home.path().display());
            if is_refused {
                assert_refused(&environment, &repo, &to);
            } else {
                run(&environment, &repo, &["push", &to, "main"]).unwrap();
            }
        }
    }

    #[test]
    fn an_agent_does_not_start_with_a_rule_that_nook_cannot_repeat() {
        let home = TempHome::new();
        let repo = repository(&home);
        let config = repo.path().join(".git/config");
        let mut text = fs::read(&config).unwrap();
        text.extend(b"[remote \"near\"]\n\turl = /caf\xe9\n");
        fs::write(&config, &text).unwrap();
        environment(Reads::AsInstalled, &home, &repo, &[]);

        let rule = b"[url \"git@example.com:\"]\n\tpushInsteadOf = \"https://example.com/\xe9/\"\n";
        text.extend(rule);
        fs::write(&config, &text).unwrap();
        let refused = without_push(&before(&[]), repo.path(), &first(&home)).unwrap_err();

        let refused = refused.to_string();
        let expected = "the agent was not started, because a rule `url.<address>.insteadOf` or \
                        `pushInsteadOf` in the configuration of Git is not UTF-8";
        assert!(refused.starts_with(expected), "{refused}");
    }

    /// Where each remote pushes, up to the address of Nook.
    fn destinations(environment: &Environment, repo: &TestRepo) -> BTreeMap<String, Vec<String>> {
        let listed = run(environment, repo, &["remote", "-v"]).unwrap();
        let mut destinations = BTreeMap::<_, Vec<String>>::new();
        for (name, address) in pushes(&listed) {
            let reached = destinations.entry(name.to_owned()).or_default();
            if !reached.last().is_some_and(|last| is_nowhere(last)) {
                reached.push(address.to_owned());
            }
        }
        destinations
    }

    fn is_nowhere(address: &str) -> bool {
        address.starts_with(NOWHERE)
    }

    /// Where Git pushes if `address` is written out. Nothing is there.
    fn destination(environment: &Environment, repo: &TestRepo, address: &str) -> String {
        let push = ["push", "-v", "--dry-run", address, "main"];
        let said = run(environment, repo, &push).unwrap_err();
        let to = { said.lines() }.find_map(|line| line.strip_prefix("Pushing to "));
        to.unwrap_or_else(|| panic!("{said}")).to_owned()
    }

    /// The addresses that the rules of the table are for, and one that no rule changes.
    const ADDRESSES: [&str; 5] = [
        "ssh://example.com/me/app.git",
        "ssh://example.com/you/app.git",
        "/mirror/me/app.git",
        "/mirror/you/app.git",
        "/plain/app.git",
    ];

    /// Remotes with one of [`ADDRESSES`] each, and in `others` more options for remotes.
    fn remotes(kind: &str, others: &str) -> String {
        let remotes = { ADDRESSES.iter().enumerate() }
            .map(|(index, address)| format!("[remote \"{kind}-{index}\"]\n\turl = {address}\n"));
        remotes.collect::<String>() + others
    }

    /// Compares where Git pushes with Nook and without it for each pair of rules, of which the first
    /// one is for the longer beginning of an address or for the same one. `is_of_user` says for each of
    /// the two whether it is in the configuration of the user or in that of the repository.
    #[track_caller]
    fn assert_no_third_place(is_of_user: [bool; 2]) {
        let home = TempHome::new();
        let repo = repository(&home);
        let clone = TestRepo::init(home.path().join("clone"));
        clone.write("file", "x\n").commit("a commit");
        let config = |repo: &TestRepo| repo.path().join(".git/config");
        let initial = fs::read_to_string(config(&repo)).unwrap();
        let two = "[remote \"two\"]\n\turl = /plain/app.git\n\turl = ssh://example.com/me/app.git\n\
                   [remote \"three\"]\n\turl = /mirror/me/app.git\n\turl = /plain/app.git\n";
        let by_pushurl = { ADDRESSES.iter().enumerate() }.map(|(index, address)| {
            format!("[remote \"by-{index}\"]\n\turl = /plain/app.git\n\tpushurl = {address}\n")
        });
        let by_pushurl: String = by_pushurl.collect();

        let kinds = ["insteadOf", "pushInsteadOf"];
        let ways = kinds.map(|kind| [("/here", kind), ("git@far.example:", kind)]);
        let ways = ways.concat();
        let mut wrong = vec![];
        for (first, second) in
            (0..ways.len() * ways.len()).map(|n| (ways[n / ways.len()], ways[n % ways.len()]))
        {
            for beginnings in [["me/", ""], ["me/", "me/"]] {
                let mut text = [String::new(), String::new()];
                for (index, (base, kind)) in [first, second].into_iter().enumerate() {
                    let base = format!("{base}/{index}/");
                    for from in ["ssh://example.com/", "/mirror/"] {
                        let prefix = format!("{from}{}", beginnings[index]);
                        text[usize::from(is_of_user[index])] += &rule(&base, kind, &prefix);
                    }
                }
                let [of_repo, of_user_text] = text;
                let at_start = remotes("start", two) + &by_pushurl;
                fs::write(config(&repo), format!("{initial}{of_repo}{at_start}")).unwrap();
                let (name, file) = of_user(&home, &of_user_text);
                let variables = [(name, file.as_str())];
                let alone = before(&variables);
                let with_nook = environment(Reads::AsInstalled, &home, &repo, &variables);
                let later = remotes("later", "");
                let all = format!("{initial}{of_repo}{at_start}{later}");
                fs::write(config(&repo), all).unwrap();
                // Without a `pushurl` of its own, which Nook does not see.
                let all = format!("{initial}{}{later}", remotes("start", two));
                fs::write(config(&clone), all).unwrap();

                // What the documentation says that Git still pushes: what a `pushInsteadOf` sends
                // to this machine, unless one to another machine, or for a local address an
                // `insteadOf`, is for the same or a longer beginning.
                let is_promised = |remote: &str, by_git: &[String]| {
                    let index = remote.strip_prefix("later-");
                    let Some(index) = index.and_then(|index| index.parse::<usize>().ok()) else {
                        return false;
                    };
                    let address = ADDRESSES[index];
                    (0..2).any(|index| {
                        let ((_, kind), other) = ([first, second][index], [second, first][index]);
                        let longer = beginnings[1 - index];
                        let is_stopped = longer.len() >= beginnings[index].len()
                            && address.contains(longer)
                            && match other {
                                (_, "insteadOf") => is_local(address),
                                (base, _) => !is_local(base),
                            };
                        let is_from_it = by_git[0].starts_with(&format!("/here/{index}/"));
                        kind == "pushInsteadOf" && is_from_it && !is_stopped
                    })
                };

                for (place, repo) in [("task", &repo), ("clone", &clone)] {
                    let sees_all = place == "task" || is_of_user == [true, true];
                    let mut by_git = destinations(&alone, repo);
                    let mut by_nook = destinations(&with_nook, repo);
                    // Git treats an address that is written out like that of a later remote.
                    for index in [0, 2] {
                        let to = destination(&with_nook, repo, ADDRESSES[index]);
                        assert_eq!(vec![to], by_nook[&format!("later-{index}")]);
                    }
                    assert_eq!(by_nook.remove("later-4").unwrap(), ["/plain/app.git"]);
                    for (remote, reached) in by_nook {
                        // The clone has no remote of a name that only the variables have.
                        let git = by_git.remove(&remote).unwrap_or_default();
                        let is_right = { reached.iter() }.all(|address| {
                            is_nowhere(address) || is_local(address) && git.contains(address)
                        });
                        let may_be_refused = !sees_all || !is_promised(&remote, &git);
                        let is_whole =
                            reached == git || may_be_refused && is_nowhere(reached.last().unwrap());
                        if !is_right || !is_whole {
                            wrong.push(format!(
                                "{first:?} {second:?} for {beginnings:?}, {remote} in the {place}: \
                                 Git {git:?}, with Nook {reached:?}"
                            ));
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn a_push_goes_where_git_sends_it_or_is_refused_with_rules_of_the_user() {
        assert_no_third_place([true, true]);
    }

    #[test]
    fn a_push_goes_where_git_sends_it_or_is_refused_with_rules_of_the_repository() {
        assert_no_third_place([false, false]);
    }

    #[test]
    fn a_push_goes_where_git_sends_it_or_is_refused_with_a_longer_rule_of_the_user() {
        assert_no_third_place([true, false]);
    }

    #[test]
    fn a_push_goes_where_git_sends_it_or_is_refused_with_a_longer_rule_of_the_repository() {
        assert_no_third_place([false, true]);
    }

    #[test]
    fn a_rule_for_one_local_address_refuses_no_other_that_begins_like_it() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            git(home.path(), &["init", "-q", "--bare", "app-local.git"]);
            repo.git(&["remote", "add", "origin", "../app.git"]);
            let far = "url.git@example.com:me/app.git.pushInsteadOf";
            repo.git(&["config", far, "../app.git"]);
            let environment = environment(reads, &home, &repo, &[]);

            assert_refused(&environment, &repo, "origin");
            run(&environment, &repo, &["push", "../app-local.git", "main"]).unwrap();
        }
    }

    /// Such as `/`, which would send every path to another machine.
    #[test]
    fn a_local_address_gets_no_push_if_a_rule_for_a_shorter_beginning_changes_it() {
        for kind in ["insteadOf", "pushInsteadOf"] {
            for prefix in ["", "/", ".", "file:"] {
                let home = TempHome::new();
                let repo = repository(&home);
                let local = home.path().join("local.git").display().to_string();
                let file = format!("file://{local}");
                repo.git(&["config", &format!("url.git@example.com:.{kind}"), prefix]);
                let environment = environment(Reads::AsInstalled, &home, &repo, &[]);

                for to in [&local, "../local.git", &file] {
                    if to.starts_with(prefix) {
                        assert_refused(&environment, &repo, to);
                    } else {
                        run(&environment, &repo, &["push", to, "main"]).unwrap();
                    }
                }
            }
        }
    }

    /// The remote itself pushes to this machine.
    #[test]
    fn the_address_of_a_fetch_that_a_rule_sends_to_another_machine_gets_no_push() {
        for reads in BOTH {
            let home = TempHome::new();
            let repo = repository(&home);
            repo.git(&["remote", "add", "origin", "/mirror/app.git"]);
            repo.git(&["remote", "set-url", "--push", "origin", "../local.git"]);
            repo.git(&["config", "url.git@example.com:.pushInsteadOf", "/mirror/"]);
            let environment = environment(reads, &home, &repo, &[]);

            for to in ["/mirror/app.git", "/mirror/app"] {
                assert_refused(&environment, &repo, to);
            }
            run(&environment, &repo, &["push", "origin", "main"]).unwrap();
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

            if takes_back(&repo) {
                pushed.unwrap();
                let first = fs::read_to_string(first(&home)).unwrap();
                assert!(!first.contains("pushurl"), "{first}");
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
            "[include]\n\tpath = more\n[user]\n\tname = me\n[credential]\n\thelper = mine\n",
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
            let helpers = if name.is_empty() {
                vec![]
            } else {
                vec!["mine"]
            };
            assert_eq!(helpers_in(&environment, &repo), helpers);
        }
    }

    /// The programs that Git asks for a password in `environment`. An empty one takes back those
    /// before it.
    fn helpers_in(environment: &Environment, repo: &TestRepo) -> Vec<String> {
        let all = ["config", "--get-all", "credential.helper"];
        let all = run(environment, repo, &all).unwrap_or_default();
        let mut helpers: Vec<_> = all
            .lines()
            .rev()
            .take_while(|name| !name.is_empty())
            .collect();
        helpers.reverse();
        helpers.into_iter().map(str::to_owned).collect()
    }

    /// What Nook takes back must have been left out before, or a person would lose a setting.
    #[test]
    fn the_program_for_passwords_is_taken_back_only_if_git_read_none_before_the_user() {
        let home = TempHome::new();
        let repo = repository(&home);
        // As the Git of Apple lists its file in Xcode.
        let script = r#"
case " $* " in
    *" --show-scope "*) printf 'unknown\0file:/xcode\0credential.helper\nosxkeychain\0' ;;
esac
exec git "$@"
"#;
        let (name, path) = other_git(&home, script);
        for (variables, is_taken_back) in [(vec![], true), (vec![(name, path.as_str())], false)] {
            without_push(&before(&variables), repo.path(), &first(&home)).unwrap();

            let first = fs::read_to_string(first(&home)).unwrap();
            let takes_back = first.contains("[credential]\n\thelper =\n");
            assert_eq!(takes_back, is_taken_back, "{first}");
        }
    }

    /// It reads a file in Xcode before all others, which no variable replaces, unless the user
    /// leaves out the configuration of the system.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_git_of_apple_asks_the_keychain_only_if_it_did_before() {
        let home = TempHome::new();
        let repo = repository(&home);
        let (name, path) = other_git(&home, "exec /usr/bin/git \"$@\"\n");
        for is_left_out in ["0", "1"] {
            let variables = [(name, path.as_str()), ("GIT_CONFIG_NOSYSTEM", is_left_out)];
            let expected = helpers_in(&before(&variables), &repo);

            let environment = without_push(&before(&variables), repo.path(), &first(&home));

            let helpers = helpers_in(&environment.unwrap(), &repo);
            assert_eq!(helpers, expected, "{is_left_out}");
        }
    }

    #[test]
    fn an_agent_does_not_start_if_its_git_could_push_or_the_file_cannot_be_written() {
        let home = TempHome::new();
        let repo = repository(&home);
        let address = "https://me:secret@example.com/me/app.git";
        repo.git(&["remote", "add", "origin", address]);
        // As Git before 2.31, which knows none of these variables.
        let script = "case \" $* \" in *' version '*) echo 'git version 2.30.2'; exit ;; esac\n\
                      unset GIT_CONFIG_COUNT GIT_CONFIG_SYSTEM\nexec git \"$@\"\n";
        let (name, path) = other_git(&home, script);
        let refused = |variables: &[(&str, &str)]| {
            let refused = without_push(&before(variables), repo.path(), &first(&home));
            refused.unwrap_err().to_string()
        };

        let too_old = refused(&[(name, &path)]);
        let expected = "the agent was not started, because its Git could push to \
                        https://example.com/me/app.git before the checks: Git 2.30.2 is too old \
                        for Nook, which needs 2.43 or later; ";
        assert!(too_old.starts_with(expected), "{too_old}");

        // Git before 2.26 does not even know how to say what Nook asks.
        let script = "case \" $* \" in\n*' version '*) echo 'git version 2.25.1' ;;\n\
                      *' --show-scope '*) echo 'unknown option' >&2; exit 129 ;;\n\
                      *) exec git \"$@\" ;;\nesac\n";
        let (name, path) = other_git(&home, script);
        let older = refused(&[(name, &path)]);
        let expected = "Git 2.25.1 is too old for Nook, which needs 2.43 or later; ";
        assert!(older.starts_with(expected), "{older}");

        // It changes the address of Nook too.
        let rule = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "url.git@example.com:.insteadOf"),
            ("GIT_CONFIG_VALUE_0", "/dev/"),
        ];
        let by_rule = refused(&rule);
        assert!(
            by_rule.contains("push to git@example.com:null/"),
            "{by_rule}"
        );
        let expected = " before the checks: a rule `url.<address>.insteadOf` in the configuration \
                        of Git sends pushes there; `git config --show-origin --get-regexp ^url` \
                        shows where it is";
        assert!(by_rule.ends_with(expected), "{by_rule}");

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
