//! The sandbox that an agent brings along.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Kind;

/// What a command could change to get out of the sandbox or to take over a login, below the
/// home folder: the data of Nook, the settings of the agents with their hooks, the keys of SSH,
/// and what macOS starts by itself.
fn protected() -> impl Iterator<Item = &'static str> {
    let settings = Kind::all().map(|kind| kind.settings());
    { [".nook"].into_iter().chain(settings) }.chain([".ssh", "Library/LaunchAgents"])
}

/// A sandbox around the commands of an agent and what they start. The system itself limits
/// where they can write and which hosts they can reach.
///
/// It is stored with each task, so a new field must be optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sandbox {
    /// The hosts that stay reachable, each of which [`Sandbox::is_host`] takes.
    pub hosts: Vec<String>,
    /// The directories that commands may write to in addition to those that the agent opens
    /// itself, as in `nook.toml`. [`Sandbox::is_directory`] takes each of them.
    #[serde(default)]
    pub write: Vec<String>,
    /// Whether commands reach the servers on this machine and can start some themselves.
    #[serde(default)]
    pub localhost: bool,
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

    /// Whether `text` is the path of a directory below `/` or `~/`. An agent could take a `*`
    /// for more than one of them, and `..` hides which one it is.
    #[must_use]
    pub fn is_directory(text: &str) -> bool {
        let below = text.strip_prefix("~/").or_else(|| text.strip_prefix('/'));
        below.is_some_and(|below| {
            let mut parts = Path::new(below).components();
            !below.is_empty()
                && !below.contains(['*', '?', '[', ']'])
                && parts.all(|part| matches!(part, Component::Normal(_)))
        })
    }

    /// What it is, in a few words for people.
    #[must_use]
    pub fn describe(&self) -> String {
        let hosts = self.hosts.iter().map(String::as_str);
        let reached: Vec<_> = hosts.chain(self.localhost.then_some("localhost")).collect();
        let reached = if reached.is_empty() {
            "no host".to_owned()
        } else {
            format!("only {}", reached.join(", "))
        };
        let written = if self.write.is_empty() {
            String::new()
        } else {
            format!(" and can also write in {}", self.write.join(", "))
        };
        format!("a sandbox for its commands, which reach {reached}{written}")
    }

    /// The absolute paths of the directories in [`Sandbox::write`], without links, for an agent
    /// with the variables `environment`.
    ///
    /// # Errors
    ///
    /// Fails with a sentence for the user if one of them would undo the sandbox.
    pub(crate) fn writable(
        &self,
        environment: &BTreeMap<OsString, OsString>,
    ) -> Result<Vec<String>, String> {
        if self.write.is_empty() {
            return Ok(Vec::new());
        }
        let home = environment.get(OsStr::new("HOME")).map(Path::new);
        let home = home.ok_or(
            "there is no HOME, so nobody can tell which directories `sandbox_write` of its \
             [[agent]] opens",
        )?;
        let protected: Vec<_> = protected().map(|name| real(&home.join(name))).collect();
        let writable = self.write.iter().map(|text| {
            let refused =
                |why: &str| format!("`sandbox_write` of its [[agent]] has {text:?}, which {why}");
            let dir = { text.strip_prefix("~/") }
                .map_or_else(|| PathBuf::from(text), |below| home.join(below));
            // With a `/` at the end, the system would follow a link.
            let dir: PathBuf = dir.components().collect();
            // A command can put a link in place of a directory that it may write to, and the
            // next agent would then get what the link leads to.
            if { dir.symlink_metadata() }.is_ok_and(|found| !found.is_dir()) {
                return Err(refused(
                    "is a link or a file: name the directory itself, without the link",
                ));
            }
            let dir = real(&dir);
            let opens = |kept: &&PathBuf| kept.starts_with(&dir) || dir.starts_with(kept);
            if let Some(kept) = protected.iter().find(opens) {
                return Err(refused(&format!(
                    "would let commands change {} and get around the sandbox: name only the \
                     directory that a tool needs",
                    kept.display()
                )));
            }
            { dir.into_os_string().into_string() }
                .map_err(|_| refused("leads to a path that is not UTF-8"))
        });
        writable.collect()
    }
}

/// `path` without links. What does not exist yet stays as it is.
fn real(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => real(parent).join(name),
            _ => path.to_owned(),
        })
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
    use std::os::unix::fs::symlink;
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

    /// A directory with a home folder in it, which is deleted at the end.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("nook-{name}-{}", std::process::id()));
            fs::create_dir_all(root.join("home")).unwrap();
            Self(root.canonicalize().unwrap())
        }

        /// The path of `below` in the home folder.
        fn path(&self, below: &str) -> String {
            let path = self.0.join("home").join(below);
            path.to_str().unwrap().to_owned()
        }

        /// What an agent with this home gets for the directory `write`.
        fn writable(&self, write: &str) -> Result<Vec<String>, String> {
            let sandbox = Sandbox {
                write: vec![write.to_owned()],
                ..Sandbox::default()
            };
            let home = self.0.join("home");
            sandbox.writable(&BTreeMap::from([("HOME".into(), home.into())]))
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_directory_is_opened_by_its_real_path_also_before_it_exists() {
        let home = Home::new("opened");
        let cache = home.path("Library/Caches/tool");
        let expected = Ok(vec![cache.clone()]);

        assert_eq!(home.writable("~/Library/Caches/tool"), expected);
        fs::create_dir_all(&cache).unwrap();
        assert_eq!(home.writable("~/Library/Caches/tool/"), expected);
        assert_eq!(home.writable(&cache), expected);
        let similar = home.path(".nook-cache");
        assert_eq!(home.writable("~/.nook-cache"), Ok(vec![similar]));

        // Nothing in the sandbox can change a link above the directory.
        let link = home.0.join("link");
        symlink(home.path("Library"), &link).unwrap();
        for below in ["Caches/tool", "Caches/new"] {
            let through = link.join(below);
            let real = home.path("Library") + "/" + below;
            assert_eq!(
                home.writable(through.to_str().unwrap()),
                Ok(vec![real]),
                "{below}"
            );
        }
    }

    #[test]
    fn a_directory_that_would_undo_the_sandbox_is_refused() {
        let home = Home::new("refused");
        for (write, kept) in [
            (&*home.path(""), ".nook"),
            (home.0.to_str().unwrap(), ".nook"),
            ("/", ".nook"),
            ("~/.nook", ".nook"),
            ("~/.nook/projects", ".nook"),
            ("~/.claude", ".claude"),
            ("~/.codex", ".codex"),
            ("~/.config", ".config/opencode"),
            ("~/.ssh/keys", ".ssh"),
            ("~/Library", "Library/LaunchAgents"),
        ] {
            let expected = format!(
                "`sandbox_write` of its [[agent]] has {write:?}, which would let commands change \
                 {} and get around the sandbox: name only the directory that a tool needs",
                home.path(kept)
            );
            assert_eq!(home.writable(write), Err(expected));
        }

        // Someone can keep their settings elsewhere, behind a link.
        let settings = home.path("dotfiles/claude");
        fs::create_dir_all(&settings).unwrap();
        symlink(&settings, home.path(".claude")).unwrap();
        let error = home.writable("~/dotfiles").unwrap_err();
        assert!(error.contains(&settings), "{error}");
    }

    #[test]
    fn a_link_or_a_file_in_place_of_a_directory_is_refused() {
        let home = Home::new("links");
        fs::create_dir(home.path("documents")).unwrap();
        symlink(home.path("documents"), home.path("cache")).unwrap();
        fs::write(home.path(".profile"), "").unwrap();
        for write in ["~/cache", "~/cache/", "~/.profile"] {
            let expected = format!(
                "`sandbox_write` of its [[agent]] has {write:?}, which is a link or a file: name \
                 the directory itself, without the link"
            );
            assert_eq!(home.writable(write), Err(expected));
        }
    }

    #[test]
    fn without_a_home_only_a_sandbox_that_opens_no_directory_is_clear() {
        let environment = BTreeMap::new();
        assert_eq!(Sandbox::default().writable(&environment), Ok(Vec::new()));
        let sandbox = Sandbox {
            write: vec!["/cache".to_owned()],
            ..Sandbox::default()
        };
        let error = sandbox.writable(&environment).unwrap_err();
        assert!(error.starts_with("there is no HOME"), "{error}");
    }

    #[test]
    fn a_directory_is_one_path_from_the_top_or_from_the_home() {
        for dir in ["/cache", "/opt/a b/", "~/.cache/uv", "~/Library/Caches/x"] {
            assert!(Sandbox::is_directory(dir), "{dir}");
        }
        for other in [
            "",
            "/",
            "~",
            "~/",
            "cache",
            "./cache",
            "~me/cache",
            "$HOME/cache",
            "~/../me",
            "/a/../b",
            "//cache",
            "~/*",
            "/a?",
            "/[ab",
            "/ab]",
        ] {
            assert!(!Sandbox::is_directory(other), "{other:?}");
        }
    }

    #[test]
    fn people_read_what_is_open() {
        let owned = |texts: &[&str]| texts.iter().map(|&text| text.to_owned()).collect();
        for (hosts, write, localhost, expected) in [
            (&[][..], &[][..], false, "no host"),
            (&[], &[], true, "only localhost"),
            (&["a.io", "b.io"], &[], false, "only a.io, b.io"),
            (&["a.io"], &[], true, "only a.io, localhost"),
            (
                &[],
                &["~/a", "/b"],
                false,
                "no host and can also write in ~/a, /b",
            ),
        ] {
            let sandbox = Sandbox {
                hosts: owned(hosts),
                write: owned(write),
                localhost,
            };
            let expected = format!("a sandbox for its commands, which reach {expected}");
            assert_eq!(sandbox.describe(), expected);
        }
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
