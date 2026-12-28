use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

use nook_test_support::{TempHome, write_executable};

use super::*;

/// A directory for the `PATH` with a program that is Git itself for [`Program::find`].
fn install(home: &TempHome) -> PathBuf {
    let (bin, commands) = (home.path().join("bin"), home.path().join("lib/git-core"));
    fs::create_dir_all(&commands).unwrap();
    fs::create_dir(&bin).unwrap();
    symlink("../../bin/git", commands.join("git")).unwrap();
    replace(&bin, "one");
    bin
}

/// Puts another program in the place of the one in `bin`.
fn replace(bin: &Path, content: &str) {
    let new = bin.join("new");
    fs::write(&new, format!("\x7fELF {content}")).unwrap();
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(new, bin.join("git")).unwrap();
}

#[test]
fn a_program_is_asked_again_until_it_is_new_enough_and_once_it_is_replaced() {
    let home = TempHome::new();
    let bin = install(&home);
    let known = Mutex::default();
    let asked = Cell::new(0);
    let look = |program: Option<Program>, says: Result<&str, &str>| {
        asked.set(0);
        let ask = || {
            asked.set(asked.get() + 1);
            says.map(|version| format!("git version {version}\n"))
                .map_err(Error::other)
        };
        let found = find_too_old(&known, program, ask).map_err(|error| error.to_string());
        (found, asked.get())
    };
    let now = || Some(Program::find(bin.as_os_str()).unwrap());
    let old = || Ok(Some("2.42.4".to_owned()));

    // Neither a failure nor an old one is kept.
    let failed = Err("no memory".to_owned());
    assert_eq!(look(now(), Err("no memory")), (failed, 1));
    assert_eq!(look(now(), Ok("2.42.4")), (old(), 1));
    assert_eq!(look(now(), Ok("2.42.4")), (old(), 1));
    assert_eq!(look(now(), Ok("2.43.0")), (Ok(None), 1));
    assert_eq!(look(now(), Ok("2.43.0")), (Ok(None), 0));

    replace(&bin, "two");
    assert_eq!(look(now(), Ok("2.42.4")), (old(), 1));
    assert_eq!(look(now(), Ok("2.44.0")), (Ok(None), 1));
    assert_eq!(look(now(), Ok("2.44.0")), (Ok(None), 0));

    // One that takes its place while Git answers was not asked.
    let before = now();
    replace(&bin, "three");
    let between = now();
    replace(&bin, "four");
    assert_eq!(look(between, Ok("2.44.0")), (Ok(None), 1));
    assert_eq!(look(now(), Ok("2.42.4")), (old(), 1));
    assert_eq!(look(before, Ok("2.44.0")), (Ok(None), 1));

    // What only leads to a Git can lead to another one.
    assert_eq!(look(None, Ok("2.44.0")), (Ok(None), 1));
    assert_eq!(look(None, Ok("2.42.4")), (old(), 1));
}

/// With the Git of this machine, whatever that is, and the way from the variables to the answer.
#[test]
fn a_git_of_the_tasks_that_is_replaced_by_an_old_one_is_noticed() {
    let home = TempHome::new();
    let path = env::var_os("PATH").unwrap();
    let mut gits = env::split_paths(&path).map(|dir| dir.join("git"));
    let real = gits.find(|git| git.is_file()).unwrap();
    let git = home.path().join("git");
    symlink(real, &git).unwrap();
    // A shim needs the other directories and variables to find the real one.
    let dirs = std::iter::once(home.path().to_owned()).chain(env::split_paths(&path));
    let own = ("PATH".into(), env::join_paths(dirs).unwrap());
    let environment: Environment = env::vars_os().chain([own]).collect();
    for _ in 0..2 {
        ensure_new_enough(Some(&environment)).unwrap();
    }

    write_executable(&git, "#!/bin/sh\necho 'git version 2.42.4'\n");

    let error = ensure_new_enough(Some(&environment)).unwrap_err();
    assert!(
        error.to_string().starts_with("Git 2.42.4 is too old"),
        "{error}"
    );
    // That of Nook itself is another one, and is not mixed up with it.
    ensure_new_enough(None).unwrap();
}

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
