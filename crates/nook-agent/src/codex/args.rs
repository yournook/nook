//! The arguments of Codex, see sections 2.1, 2.5, and 2.8 of `docs/agent-behavior.md`.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::options::{WithValue, take};
use crate::{Arg, StartContext};

/// Overrides a key of the configuration for one run.
const CONFIG: WithValue = WithValue {
    short: Some("-c"),
    long: "--config",
};

pub(super) const SANDBOX: WithValue = WithValue {
    short: Some("-s"),
    long: "--sandbox",
};

/// The subcommand that works alone. Its options come after it.
const EXEC: &str = "exec";

/// Without it, the interactive program talks to a server in the background, and nobody knows
/// whether the hooks of this run get there.
const NO_DAEMON: &str = "--no-daemon";

/// The arguments for `key=value`, where `value` is TOML.
pub(super) fn config(key: &str, value: &str) -> [String; 2] {
    ["-c".to_owned(), format!("{key}={value}")]
}

/// The keys of the configuration that `args` override.
pub(super) fn overridden(args: &[String]) -> Result<Vec<String>, String> {
    let overrides = take(&mut args.to_vec(), &CONFIG)?;
    let keys = overrides.iter().map(|text| {
        let key = text.split_once('=').map_or(text.as_str(), |(key, _)| key);
        key.trim().to_owned()
    });
    Ok(keys.collect())
}

/// The arguments `user` with `added` where Codex takes them as options: after `exec`, or in
/// front of everything in a conversation.
pub(super) fn put_in(user: Vec<String>, mut added: Vec<String>) -> Vec<Arg> {
    let mut options = user.iter().take_while(|&arg| arg != "--");
    let at = if let Some(exec) = options.clone().position(|arg| arg == EXEC) {
        exec + 1
    } else {
        if !options.any(|arg| arg == NO_DAEMON) {
            added.push(NO_DAEMON.to_owned());
        }
        0
    };
    let mut args: Vec<_> = user.into_iter().map(Arg::User).collect();
    args.splice(at..at, added.into_iter().map(Arg::Nook));
    args
}

/// The directory with the configuration of the user. It starts with `~` if `environment` does
/// not name one.
pub(super) fn home(environment: &BTreeMap<OsString, OsString>) -> PathBuf {
    let named = environment.get(OsStr::new("CODEX_HOME"));
    let named = named.filter(|dir| !dir.is_empty());
    named.map_or_else(|| PathBuf::from("~/.codex"), PathBuf::from)
}

/// The same directory as a path that can be opened, or `None` if there is no `HOME` to find it.
pub(super) fn absolute_home(context: &StartContext<'_>) -> Option<PathBuf> {
    let home = home(context.environment);
    let home = match home.strip_prefix("~") {
        Ok(below) => PathBuf::from(context.environment.get(OsStr::new("HOME"))?).join(below),
        Err(_) => home,
    };
    // A relative one counts from where Codex runs.
    Some(context.worktree.join(home))
}

#[cfg(test)]
mod tests {
    use super::{overridden, put_in};
    use crate::Arg;

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|&arg| arg.to_owned()).collect()
    }

    #[test]
    fn an_override_names_its_key_in_every_form() {
        let args = owned(&["-c", "a=1", "-cb=2", "--config=c", "-c", " x.y = 1"]);
        assert_eq!(overridden(&args).unwrap(), ["a", "b", "c", "x.y"]);
    }

    #[test]
    fn what_nook_adds_comes_after_exec_or_first_in_a_conversation() {
        let put = |user: &[&str]| {
            let args = put_in(owned(user), owned(&["+"])).into_iter();
            let args = args.map(|arg| match arg {
                Arg::Nook(arg) => format!("nook:{arg}"),
                Arg::User(arg) => arg,
            });
            args.collect::<Vec<_>>()
        };
        assert_eq!(
            put(&["-m", "x", "exec", "--", "{prompt}"]),
            ["-m", "x", "exec", "nook:+", "--", "{prompt}"]
        );
        assert_eq!(
            put(&["--", "exec"]),
            ["nook:+", "nook:--no-daemon", "--", "exec"]
        );
        assert_eq!(put(&["--no-daemon"]), ["nook:+", "--no-daemon"]);
    }
}
