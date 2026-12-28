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
