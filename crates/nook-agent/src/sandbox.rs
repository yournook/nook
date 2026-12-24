//! The sandbox that an agent brings along.

use serde::{Deserialize, Serialize};

/// A sandbox around the commands of an agent and what they start. The system itself limits
/// where they can write and which hosts they can reach.
///
/// It is stored with each task, so a new field must be optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sandbox {
    /// The hosts that stay reachable, each of which [`Sandbox::is_host`] takes.
    pub hosts: Vec<String>,
}

impl Sandbox {
    /// Whether `text` names a host, such as `crates.io`, or all below one, such as
    /// `*.example.com`. An agent would take anything else for a host that does not exist, or
    /// for all of them.
    #[must_use]
    pub fn is_host(text: &str) -> bool {
        let below = text.strip_prefix("*.");
        let labels = below.unwrap_or(text).split('.');
        let is_label = |label: &str| {
            !label.is_empty() && { label.bytes() }
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        // `*.com` would be nearly everything.
        below.is_none_or(|below| below.contains('.')) && labels.into_iter().all(is_label)
    }

    /// What it is, in a few words for people.
    #[must_use]
    pub fn describe(&self) -> String {
        if self.hosts.is_empty() {
            "a sandbox for its commands, which reach no host".to_owned()
        } else {
            let hosts = self.hosts.join(", ");
            format!("a sandbox for its commands, which reach only {hosts}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sandbox;

    #[test]
    fn a_host_is_a_name_without_anything_around_it() {
        for host in [
            "crates.io",
            "localhost",
            "10.0.0.1",
            "a-b.c",
            "*.example.com",
        ] {
            assert!(Sandbox::is_host(host), "{host}");
        }
        for other in [
            "",
            "*",
            "*.com",
            "*.",
            "a.*.com",
            "crates..io",
            "https://crates.io",
            "crates.io/api",
            "crates.io:443",
            " crates.io",
        ] {
            assert!(!Sandbox::is_host(other), "{other:?}");
        }
    }
}
