//! The oldest Git that Nook works with.
//!
//! Of what Nook needs, Git got the attributes from a commit (`GIT_ATTR_SOURCE`) last, in 2.41, and
//! an older one ignores that without a word. The limit is a little above it, at the Git of Ubuntu
//! 24.04, because CI can run the tests with that one, and few people have one in between.
//!
//! A Git that is too old is refused where a person asks for something, and never when the daemon
//! starts or when it goes on by itself.

use std::path::Path;

use super::{Git, Hooks};
use crate::Error;
use crate::environment::Environment;

/// The job "Oldest Git" in `.github/workflows/ci.yml` and `docs/install.md` name it too.
const OLDEST: (u32, u32) = (2, 43);

/// Fails if the Git in `environment`, that of the tasks, or else that of nook itself, is too old
/// for Nook.
///
/// # Errors
///
/// Also fails if there is no Git.
pub(crate) fn ensure_new_enough(environment: Option<&Environment>) -> Result<(), Error> {
    let git = Git::new(Hooks::Off, environment, Path::new("/"));
    let said = git.args(["version"]).text()?;
    let Some(version) = too_old(&said) else {
        return Ok(());
    };
    let (major, minor) = OLDEST;
    let what_to_do = if environment.is_some() {
        "it is the one that the tasks find, in the PATH of your login shell or in that under [env] \
         in a nook.toml; put a newer one there, and run `nook daemon stop` once no task is active, \
         because the daemon asks the login shell only when it starts"
    } else {
        "install a newer one, and if `git --version` shows that already, run `nook daemon stop` \
         once no task is active, because the daemon keeps the PATH that it started with"
    };
    Err(Error::other(format!(
        "Git {version} is too old for Nook, which needs {major}.{minor} or later; {what_to_do}"
    )))
}

/// The version in `said`, the output of `git version`, if it is older than [`OLDEST`]. One that
/// Nook cannot read is not taken for old.
fn too_old(said: &str) -> Option<&str> {
    let version = said.trim().strip_prefix("git version ")?;
    let mut numbers = version.split('.').map(str::parse);
    let (Ok(major), Ok(minor)) = (numbers.next()?, numbers.next()?) else {
        return None;
    };
    ((major, minor) < OLDEST).then_some(version)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{OLDEST, too_old};

    #[test]
    fn a_version_is_too_old_below_the_oldest_one_and_unknown_ones_are_not() {
        for (version, is_old) in [
            ("1.99.0", true),
            ("2.9.5", true),
            ("2.39.5 (Apple Git-154)", true),
            ("2.42.4", true),
            ("2.43.0", false),
            ("2.43.GIT", false),
            ("2.44.0.rc1.15.gabcdef", false),
            ("2.100.0", false),
            ("3.0.0", false),
            ("next", false),
            ("2.next", false),
        ] {
            let said = format!("git version {version}\n");
            assert_eq!(too_old(&said), is_old.then_some(version));
        }
        assert_eq!(too_old("something else 1.0.0"), None);
    }

    #[test]
    fn the_documentation_and_ci_name_the_oldest_version() {
        let read = |path: &str| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            fs::read_to_string(root.join(path)).unwrap()
        };
        let (major, minor) = OLDEST;
        let version = format!("{major}.{minor}");
        let install = read("docs/install.md");
        assert!(install.contains(&format!("Git {version} or later")));
        let ci = read(".github/workflows/ci.yml");
        assert!(ci.contains(&format!("run: bash scripts/oldest-git.sh {version}\n")));
    }
}
