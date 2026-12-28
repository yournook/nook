use std::cell::Cell;
use std::fs;

use nook_test_support::TempHome;

use super::*;

/// Is held until it is dropped. With a real lock, a program that another test starts could still
/// have it for a moment.
struct Held<'a>(&'a Cell<bool>);

impl<'a> Held<'a> {
    fn new(is_held: &'a Cell<bool>) -> Self {
        is_held.set(true);
        Self(is_held)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[test]
fn git_is_asked_again_and_the_lock_decides_only_what_the_last_error_is() {
    let changing = Some("a worktree of the repository may be half made or half removed just now");
    let failed = Some("Git failed");
    // How often Git fails, what is seen, the error, and how often there is a pause.
    for (fails, seen, error, paused) in [
        (0, "excluded", None, 0),
        (1, "excluded", None, 1),
        (1, "possible", None, 1),
        (TRIES, "excluded", None, TRIES),
        (TRIES, "possible", None, TRIES),
        (TRIES, "unknown", None, TRIES),
        (TRIES + 1, "excluded", failed, TRIES),
        (TRIES + 1, "possible", changing, TRIES),
        (TRIES + 1, "unknown", failed, TRIES),
    ] {
        let case = format!("{fails} {seen}");
        let [lists, pauses] = [0; 2].map(Cell::new);
        let [is_held, was_held] = [false; 2].map(Cell::new);
        let list = || {
            was_held.set(is_held.get());
            lists.set(lists.get() + 1);
            if lists.get() > fails {
                Ok(b"listed".to_vec())
            } else {
                Err(Error::other("Git failed"))
            }
        };
        let look = || match seen {
            "excluded" => Change::Excluded {
                _lock: Held::new(&is_held),
            },
            "possible" => Change::Possible,
            _ => Change::Unknown,
        };
        let listed = list_between_changes(list, look, || {
            assert!(!is_held.get(), "{case}");
            pauses.set(pauses.get() + 1);
        });
        match error {
            None => assert_eq!(listed.unwrap(), b"listed", "{case}"),
            Some(error) => assert_eq!(listed.unwrap_err().to_string(), error, "{case}"),
        }
        assert_eq!((pauses.get(), lists.get()), (paused, paused + 1), "{case}");
        // Nothing can change while Git is asked for the last time.
        let is_last = paused == TRIES;
        assert_eq!(was_held.get(), is_last && seen == "excluded", "{case}");
        assert!(!is_held.get(), "{case}");
    }
}

#[test]
fn only_the_lock_of_a_project_here_says_whether_there_can_be_a_change() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let [app, other] = ["app", "other"].map(|name| {
        let repo = home.path().join(name);
        fs::create_dir_all(repo.join(".git")).unwrap();
        repo
    });
    let git_dir = app.join(".git").canonicalize().unwrap();
    let look = || Change::look(&nook, &git_dir);

    assert!(matches!(look(), Change::Unknown));
    assert!(!nook.root().exists());
    home.register_project("other", &other);
    assert!(matches!(look(), Change::Unknown));
    let there: Vec<_> = fs::read_dir(nook.root()).unwrap().collect();
    assert_eq!(there.len(), 1, "{there:?}");

    home.register_project("app", &app);
    let excluded = look();
    assert!(matches!(excluded, Change::Excluded { .. }));
    let path = nook.project_lock(&"app".parse().unwrap());
    assert!(ProjectLock::try_acquire(&path).unwrap().is_none());
    assert!(matches!(look(), Change::Possible));

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(look(), Change::Unknown));
    fs::remove_dir(&path).unwrap();
    fs::write(nook.projects_file(), "[").unwrap();
    assert!(matches!(look(), Change::Unknown));
}
