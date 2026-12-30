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

use crate::Error;
use crate::repository::git::{Git, Hooks, ensure_new_enough, without_logins};
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::private;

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
mod tests;
