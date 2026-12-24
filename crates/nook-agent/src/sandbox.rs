//! The sandbox that an agent brings along.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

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

/// Fails if one of `programs`, which a sandbox needs on the system `os`, is not in the `PATH` of
/// `environment`. Each has its package, which has the same name on the distributions that the
/// error names.
pub(crate) fn check_programs(
    os: &str,
    environment: &BTreeMap<OsString, OsString>,
    programs: &[(&str, &str)],
) -> Result<(), String> {
    if os != "linux" {
        return Ok(());
    }
    let path = environment.get(OsStr::new("PATH"));
    let dirs: Vec<_> = path.into_iter().flat_map(std::env::split_paths).collect();
    let missing: Vec<_> = programs
        .iter()
        .filter(|(program, _)| !dirs.iter().any(|dir| dir.join(program).is_file()))
        .map(|&(_, package)| package)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let packages = missing.join(" ");
    Err(format!(
        "its sandbox needs packages that are missing: {}. Run `sudo apt-get install {packages}` \
         on Debian and Ubuntu, or `sudo dnf install {packages}` on Fedora, or set \
         sandbox = false in its [[agent]]",
        missing.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;

    use super::{Sandbox, check_programs};

    #[test]
    fn on_linux_the_missing_packages_are_named_with_how_to_install_them() {
        let programs = [("bwrap", "bubblewrap"), ("socat", "socat")];
        let root = std::env::temp_dir().join(format!("nook-programs-{}", std::process::id()));
        let (bwrap, socat) = (root.join("a"), root.join("b"));
        for (dir, program) in [(&bwrap, "bwrap"), (&socat, "socat")] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join(program), "").unwrap();
        }
        // A directory of that name is no program.
        fs::create_dir_all(bwrap.join("socat")).unwrap();
        let check = |os, dirs: &[&PathBuf]| {
            let path = std::env::join_paths(dirs).unwrap();
            check_programs(os, &BTreeMap::from([("PATH".into(), path)]), &programs)
        };
        let error = |named: &str, packages: &str| {
            Err(format!(
                "its sandbox needs packages that are missing: {named}. Run `sudo apt-get install \
                 {packages}` on Debian and Ubuntu, or `sudo dnf install {packages}` on Fedora, \
                 or set sandbox = false in its [[agent]]"
            ))
        };
        let both = error("bubblewrap, socat", "bubblewrap socat");

        assert_eq!(check("linux", &[&bwrap, &socat]), Ok(()));
        assert_eq!(check("linux", &[&bwrap]), error("socat", "socat"));
        assert_eq!(check("linux", &[&socat]), error("bubblewrap", "bubblewrap"));
        assert_eq!(check("linux", &[&root]), both);
        assert_eq!(check_programs("linux", &BTreeMap::new(), &programs), both);
        assert_eq!(check("macos", &[&root]), Ok(()));
        fs::remove_dir_all(&root).unwrap();
    }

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
