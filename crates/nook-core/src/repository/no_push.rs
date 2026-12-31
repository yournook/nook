//! Keeping the Git of an agent from pushing to another machine by mistake. This is no boundary: an
//! agent can remove the variables.
//!
//! nook gives Git options in variables, which every script that the agent starts inherits. They put
//! [`NOWHERE`] in front of the address of a push, also for a remote that the agent adds. Addresses
//! on this machine stay, because tests push to local repositories.
//!
//! - The rule with the longest prefix wins, so the prefix of each `pushInsteadOf` of the user gets
//!   [`NOWHERE`] too, unless the rule leads to this machine. An `insteadOf` is never followed,
//!   because Git looks at it only where no rule for pushes matches.
//! - No rule applies to a `pushurl`. So the remotes that push to another machine when the agent
//!   starts also get [`NOWHERE`] as their `pushurl`.
//! - The options are for every repository in which the agent starts Git, so nook never repeats an
//!   address or a rule of the user, which could lead to a wrong place in another repository.
//! - Git pushes to each `pushurl` in their order, and ends at the first one that does not exist.
//!   Only since 2.46, an empty one takes back those before it. So [`NOWHERE`] also comes first, in
//!   a file that Git reads in the place of the configuration of the system, which it includes.
//!
//! A script can lose the variables, with a `GIT_CONFIG_COUNT` of its own or on the other side of a
//! local push, or the file, with `GIT_CONFIG_NOSYSTEM` or `GIT_CONFIG_SYSTEM`. So each has all
//! refusals. Without the file, Git still follows a `pushInsteadOf` of the user to another machine
//! for an address that no remote had at the start, and before 2.46 it pushes to a `pushurl` of the
//! user first.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::repository::git::{Git, Hooks, ensure_new_enough, without_logins};
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::private;

/// Cannot exist, because `/dev/null` is no directory. Git prints it when the push fails.
const NOWHERE: &str =
    "/dev/null/An agent cannot push. End your work, and nook pushes it after the checks passed./";

const LOCAL: [&str; 3] = ["/", ".", "file://"];

/// Without it, Git reads none of the options of the environment.
pub(crate) const COUNT: &str = "GIT_CONFIG_COUNT";

pub(crate) const SYSTEM: &str = "GIT_CONFIG_SYSTEM";

#[derive(Debug)]
struct Rule {
    base: String,
    prefix: String,
    is_for_pushes: bool,
}

#[derive(Debug)]
enum BeforeUser {
    System(PathBuf),
    /// Only a file that no variable names, such as the one that the Git of Apple has in Xcode.
    Unnamed,
    Nothing,
}

/// The options that `environment` already gives to Git stay. `first` is written for it, and has to
/// be there as long as the agent runs.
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

/// `listed` is from `git remote -v`. Git before 2.46 lists an empty address too, and cannot push to
/// it.
fn pushes(listed: &str) -> impl Iterator<Item = (&str, &str)> {
    let pushes = listed
        .lines()
        .filter_map(|line| line.strip_suffix(" (push)"));
    let pushes = pushes.filter_map(|push| push.split_once('\t'));
    pushes.filter(|(_, address)| !address.is_empty())
}

/// The addresses on other machines that a push reaches, from `git remote -v`.
fn pushed_elsewhere(listed: &str) -> Vec<&str> {
    let mut ended = None;
    let addresses = pushes(listed).filter_map(|(name, address)| {
        if address.starts_with(NOWHERE) {
            ended = Some(name);
        }
        (ended != Some(name) && !is_local(address)).then_some(address)
    });
    addresses.collect()
}

fn with_first(environment: &Environment, first: &Path) -> Environment {
    environment.with_overrides(&BTreeMap::from([
        (SYSTEM.to_owned(), first.display().to_string()),
        // If the user has set this to 1, Git would not read `first`. With 0, the Git of Apple reads
        // its file in Xcode again, of which `first` takes back only the keychain.
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "0".to_owned()),
    ]))
}

fn with_options(environment: &Environment, options: Vec<(String, String)>) -> Environment {
    let count = environment.variables().get(OsStr::new(COUNT));
    // Git takes an empty count for 0, and has just refused any other that is no number.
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
    // Files that it includes come after its own option for that.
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

fn first_file(
    for_addresses: &[(&str, String)],
    refused: &BTreeSet<String>,
    before: &BeforeUser,
) -> Vec<u8> {
    let quoted =
        |text: &str| { text.replace('\\', r"\\").replace('"', "\\\"") }.replace('\n', r"\n");
    let mut text = String::new();
    // Of two rules for the same beginning, the one wins whose new address Git has read first. That
    // is NOWHERE here.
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
        // An empty helper takes back those before it, in every Git.
        BeforeUser::Nothing => text.push_str("[credential]\n\thelper =\n"),
    }
    text.into_bytes()
}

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
             `pushInsteadOf` in the configuration of Git is not UTF-8, so nook cannot keep a push \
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

fn stays(rule: &Rule, rules: &[Rule]) -> bool {
    // Of two rules for the same beginning, Git takes the one whose new address it read first. Nook
    // has those in LOCAL first, so they would win.
    let wins_by_nook = LOCAL.contains(&rule.base.as_str())
        && rules.iter().any(|other| {
            other.is_for_pushes && other.prefix == rule.prefix && other.base != rule.base
        });
    is_local(&rule.base) && !wins_by_nook
}

/// Each is a new beginning and the one that it replaces. None has an address of the user, because
/// Git may send the push elsewhere in another repository.
fn for_addresses(rules: &[Rule]) -> Vec<(&'static str, String)> {
    let mut nooks = vec![(NOWHERE, String::new())];
    for local in LOCAL {
        // Nook's rule for `local` would win over a shorter one of the user.
        if !rules.iter().any(|rule| local.starts_with(&rule.prefix)) {
            nooks.push((local, local.to_owned()));
        }
    }
    for rule in rules {
        let is_refused = if rule.is_for_pushes {
            !stays(rule, rules)
        } else {
            // The rule for every address is enough. But a local address would win with its
            // exemption, and Git may send the push elsewhere.
            is_local(&rule.prefix)
        };
        if is_refused {
            nooks.push((NOWHERE, rule.prefix.clone()));
        }
    }
    nooks
}

/// The addresses of the remotes that one of `rules` sends to another machine. Without the file,
/// that rule wins over the one of nook for the same beginning, but not over one for the whole
/// address. Each is there as it is written and as `git remote -v` shows it, with and without its
/// end.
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
        // Git may take either of two for the same beginning.
        matching
            .filter(|rule| Some(rule.prefix.len()) == longest)
            .any(|rule| !stays(rule, rules))
    };
    // Tests and reports of crashes print the variables.
    addresses.retain(|address| !has_secret(address) && is_refused(address));
    Ok(addresses)
}

/// The user of SSH is neither a password nor a token.
fn has_secret(address: &str) -> bool {
    !address.starts_with("ssh://") && without_logins(address) != address
}

fn instead_of(base: &str, prefix: &str) -> (String, String) {
    (format!("url.{base}.pushInsteadOf"), prefix.to_owned())
}

/// The remotes that push to another machine, and those that would push to one more address with the
/// options `for_addresses`: if a rule for pushes matches one address of a remote, Git pushes to no
/// other one of it, and those of nook match them all.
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

fn for_remotes(refused: &BTreeSet<String>) -> impl Iterator<Item = (String, String)> {
    refused.iter().flat_map(|name| {
        let key = format!("remote.{name}.pushurl");
        // Since Git 2.46, an empty `pushurl` takes back those before it, also one of the user that
        // of the first file.
        [(key.clone(), String::new()), (key, NOWHERE.to_owned())]
    })
}

fn is_local(address: &str) -> bool {
    LOCAL.iter().any(|local| address.starts_with(local))
}

#[cfg(test)]
mod tests;
