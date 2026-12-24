//! The arguments of Codex, see sections 2.1, 2.5, and 2.8 of `docs/agent-behavior.md`.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::Arg;

/// An option that has a value.
pub(super) struct WithValue {
    short: &'static str,
    long: &'static str,
}

/// Overrides a key of the configuration for one run.
pub(super) const CONFIG: WithValue = WithValue {
    short: "-c",
    long: "--config",
};

pub(super) const SANDBOX: WithValue = WithValue {
    short: "-s",
    long: "--sandbox",
};

/// The subcommand that works alone. Its options come after it.
const EXEC: &str = "exec";

/// Without it, the interactive program talks to a server in the background, and nobody knows
/// whether the hooks of this run get there.
const NO_DAEMON: &str = "--no-daemon";

/// The arguments for `key=value`, where `value` is TOML.
pub(super) fn config(key: &str, value: &str) -> [String; 2] {
    [CONFIG.short.to_owned(), format!("{key}={value}")]
}

/// Takes `option` out of `args`, and returns its values. What comes after `--` is no option.
pub(super) fn take(args: &mut Vec<String>, option: &WithValue) -> Result<Vec<String>, String> {
    let (mut values, mut others) = (Vec::new(), Vec::new());
    let mut rest = std::mem::take(args).into_iter();
    while let Some(arg) = rest.next() {
        if arg == option.short || arg == option.long {
            let value = rest.next();
            values.push(value.ok_or_else(|| format!("{arg} in its args has no value"))?);
        } else if let Some(value) = joined(&arg, option) {
            values.push(value.to_owned());
        } else {
            let is_end = arg == "--";
            others.push(arg);
            if is_end {
                others.extend(rest.by_ref());
            }
        }
    }
    *args = others;
    Ok(values)
}

/// The value in `arg`, if it is `option` with its value in one word.
fn joined<'a>(arg: &'a str, option: &WithValue) -> Option<&'a str> {
    let long = arg.strip_prefix(option.long);
    long.and_then(|rest| rest.strip_prefix('=')).or_else(|| {
        let rest = arg.strip_prefix(option.short)?;
        Some(rest.strip_prefix('=').unwrap_or(rest))
    })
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

#[cfg(test)]
mod tests {
    use super::{CONFIG, SANDBOX, overridden, put_in, take};
    use crate::Arg;

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|&arg| arg.to_owned()).collect()
    }

    #[test]
    fn an_option_is_found_in_every_form_but_not_after_the_end_of_the_options() {
        let all = [
            "exec",
            "-c",
            "a=1",
            "-cb=2",
            "-c=c=3",
            "--config",
            "d=4",
            "--config=e=5",
            "--color",
            "--",
            "-c",
            "f=6",
        ];
        let mut args = owned(&all);
        assert_eq!(
            take(&mut args, &CONFIG),
            Ok(owned(&["a=1", "b=2", "c=3", "d=4", "e=5"]))
        );
        assert_eq!(args, ["exec", "--color", "--", "-c", "f=6"]);
        assert_eq!(overridden(&owned(&all)).unwrap(), ["a", "b", "c", "d", "e"]);
        assert_eq!(overridden(&owned(&["-c", " x.y = 1"])).unwrap(), ["x.y"]);

        let missing = take(&mut owned(&["--sandbox"]), &SANDBOX);
        assert_eq!(
            missing,
            Err("--sandbox in its args has no value".to_owned())
        );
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
