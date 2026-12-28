//! How `OpenCode` 2 keeps several logins apart. Section 4.10 of `docs/agent-behavior.md` says what
//! is known about that, and what nobody has tried.

use crate::{DataDir, Login, SignOut};

/// Runs the tools in a server that belongs to the process group of the agent.
const STANDALONE: &str = "--standalone";

/// The logins and the conversations are in one database, and `OPENCODE_DB` moves only that. The
/// settings, the cache, and the log stay where they are, so a home has nothing to share.
///
/// A client finds the server in the background through a file in `XDG_STATE_HOME`. With a directory
/// of its own there, a sign-in finds no server of the user, and leaves none for them to find.
pub(super) const LOGIN: Login = Login {
    home: "OPENCODE_DB",
    file: Some("opencode.db"),
    default: Some(DataDir {
        variable: "XDG_DATA_HOME",
        below_home: ".local/share",
        name: "opencode",
    }),
    sign_in: &["auth", "login"],
    // `auth logout` takes one provider and one login, and a home can have several of both.
    sign_out: SignOut::WithHome {
        args: &["service", "stop"],
        server: "state/opencode/service.json",
    },
    signing: &[("XDG_STATE_HOME", "state")],
    shared: &[],
    // A saved login comes before a key in the environment.
    deciding: &[],
    check_args,
    check_version: Some(check_version),
};

/// Fails if a server in the background could run an agent with these `args`.
pub(super) fn check_args(args: &[String]) -> Result<(), String> {
    let mut options = args.iter().take_while(|&arg| arg != "--");
    if options.any(|arg| arg == STANDALONE) {
        return Ok(());
    }
    Err(format!(
        "`{STANDALONE}` is missing in its args: without it, a server in the background can run its \
         tools, where Nook can neither refuse nor stop them, and with another login. Add \
         \"{STANDALONE}\" to its args and its interactive_args"
    ))
}

/// `OpenCode` 1 does not know the variable, so a sign-in would replace the login of the user.
fn check_version(printed: &[u8]) -> Result<(), String> {
    let printed = String::from_utf8_lossy(printed);
    let major = printed.split_whitespace().find_map(|word| {
        let (major, _) = word.strip_prefix('v').unwrap_or(word).split_once('.')?;
        major.parse::<u32>().ok()
    });
    let is = match major {
        Some(2) => return Ok(()),
        Some(major) => format!("this is version {major}"),
        None => "this one does not say its version".to_owned(),
    };
    Err(format!(
        "only OpenCode 2, the package `@opencode/cli`, keeps accounts apart, and {is}"
    ))
}

#[cfg(test)]
mod tests;
