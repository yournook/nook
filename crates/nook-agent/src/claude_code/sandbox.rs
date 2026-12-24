//! The settings that turn on the sandbox of Claude Code, see section 1.9 of
//! `docs/agent-behavior.md`.
//!
//! Hooks run outside of it, so `nook hook` reaches the daemon without an opening.

use serde_json::{Map, Value, json};

use crate::Sandbox;

/// The programs that the sandbox needs on Linux, each with its package. Without one, Claude Code
/// would not start either, but does not say what to install.
pub(super) const PROGRAMS: [(&str, &str); 2] = [("bwrap", "bubblewrap"), ("socat", "socat")];

/// Turns the sandbox on in `settings`, which can have settings of the user for it.
pub(super) fn turn_on(settings: &mut Map<String, Value>, sandbox: &Sandbox) -> Result<(), String> {
    let own = object_in(settings, "sandbox", "sandbox")?;
    if own.contains_key("excludedCommands") {
        return Err(
            "`sandbox.excludedCommands` in its settings lets commands run outside of the \
             sandbox: take it out, or set sandbox = false in its [[agent]]"
                .to_owned(),
        );
    }
    for (key, value) in [
        ("enabled", true),
        ("failIfUnavailable", true),
        // Otherwise the agent can run a command that failed again outside of the sandbox.
        ("allowUnsandboxedCommands", false),
    ] {
        own.insert(key.to_owned(), value.into());
    }
    // Otherwise commands in the sandbox may run although the user did not allow them.
    own.entry("autoAllowBashIfSandboxed")
        .or_insert_with(|| false.into());
    let network = object_in(own, "network", "sandbox.network")?;
    if network.contains_key("allowedDomains") {
        return Err(
            "`sandbox.network.allowedDomains` is in its settings: name these hosts in \
             `sandbox_hosts` of its [[agent]] instead"
                .to_owned(),
        );
    }
    network.insert("allowedDomains".to_owned(), json!(sandbox.hosts));
    Ok(())
}

/// The object `key` in `parent`, which is created if it is missing. `path` is its name for the
/// user.
fn object_in<'a>(
    parent: &'a mut Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    parent
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("`{path}` in its settings is not an object"))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::turn_on;
    use crate::Sandbox;

    /// The settings `own` with a sandbox that reaches `hosts`.
    fn turned_on(own: &Value, hosts: &[&str]) -> Result<Value, String> {
        let mut settings = own.as_object().unwrap().clone();
        let hosts = hosts.iter().map(|&host| host.to_owned()).collect();
        turn_on(&mut settings, &Sandbox { hosts })?;
        Ok(Value::Object(settings))
    }

    #[test]
    fn no_command_gets_out_of_the_sandbox_and_only_the_hosts_are_open() {
        for hosts in [&[][..], &["crates.io", "*.example.com"]] {
            let expected = json!({ "sandbox": {
                "enabled": true,
                "failIfUnavailable": true,
                "allowUnsandboxedCommands": false,
                "autoAllowBashIfSandboxed": false,
                "network": { "allowedDomains": hosts },
            } });
            assert_eq!(turned_on(&json!({}), hosts), Ok(expected));
        }
    }

    #[test]
    fn the_other_settings_of_the_user_stay_and_none_turns_the_sandbox_off() {
        let own = json!({ "model": "haiku", "sandbox": {
            "enabled": false,
            "failIfUnavailable": false,
            "allowUnsandboxedCommands": true,
            "autoAllowBashIfSandboxed": true,
            "filesystem": { "allowWrite": ["~/.npm"] },
            "network": { "allowLocalBinding": true },
        } });
        let expected = json!({ "model": "haiku", "sandbox": {
            "enabled": true,
            "failIfUnavailable": true,
            "allowUnsandboxedCommands": false,
            "autoAllowBashIfSandboxed": true,
            "filesystem": { "allowWrite": ["~/.npm"] },
            "network": { "allowLocalBinding": true, "allowedDomains": ["crates.io"] },
        } });
        assert_eq!(turned_on(&own, &["crates.io"]), Ok(expected));
    }

    #[test]
    fn settings_that_say_something_else_than_the_agent_are_an_error() {
        for (own, reason) in [
            (json!(true), "`sandbox` in its settings is not an object"),
            (
                json!({ "network": [] }),
                "`sandbox.network` in its settings is not an object",
            ),
            (
                json!({ "excludedCommands": ["docker"] }),
                "`sandbox.excludedCommands` in its settings lets commands run outside of the \
                 sandbox: take it out, or set sandbox = false in its [[agent]]",
            ),
            (
                json!({ "network": { "allowedDomains": ["github.com"] } }),
                "`sandbox.network.allowedDomains` is in its settings: name these hosts in \
                 `sandbox_hosts` of its [[agent]] instead",
            ),
        ] {
            let error = turned_on(&json!({ "sandbox": own }), &[]);
            assert_eq!(error, Err(reason.to_owned()));
        }
    }
}
