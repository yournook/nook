use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use nook_test_support::TempHome;

use super::{Error, find, home_of_user};

/// The home of the person who runs this is `/home/me`.
fn found(named: Option<&str>, home: &str, is_release: bool) -> Result<PathBuf, String> {
    let of_user = || Ok(Some("/home/me".into()));
    let found = find(
        named.map(Into::into),
        Some(home.into()),
        is_release,
        of_user,
    );
    found.map_err(|error| error.to_string())
}

#[test]
fn a_release_opens_the_directory_in_the_home() {
    assert_eq!(found(None, "/home/me", true), Ok("/home/me/.nook".into()));
    assert_eq!(found(None, "/tmp/try", true), Ok("/tmp/try/.nook".into()));
}

#[test]
fn a_build_for_developers_does_not_open_the_directory_of_the_person_who_runs_it() {
    let refused = found(None, "/home/me", false).unwrap_err();
    assert_eq!(
        refused,
        "this nook is a build for developers, which does not open /home/me/.nook by itself, \
         because your installed nook may use that; set NOOK_DATA_DIR to another directory with a \
         short path, such as /tmp/nook-dev, or to /home/me/.nook if you mean it"
    );
    assert_eq!(found(None, "/home/me/", false).unwrap_err(), refused);
    assert_eq!(found(None, "/tmp/try", false), Ok("/tmp/try/.nook".into()));
}

#[test]
fn the_variable_wins_and_can_name_the_directory_in_the_home() {
    for is_release in [false, true] {
        for named in ["/tmp/nook-dev", "/home/me/.nook"] {
            assert_eq!(found(Some(named), "/home/me", is_release), Ok(named.into()));
        }
        for relative in ["", ".nook", "~/.nook"] {
            assert_eq!(
                found(Some(relative), "/home/me", is_release).unwrap_err(),
                format!("NOOK_DATA_DIR must be an absolute path, not {relative:?}")
            );
        }
    }
}

#[test]
fn a_link_to_the_directory_of_the_person_is_refused_too() {
    let home = TempHome::new();
    let [me, other] = ["me", "other"].map(|name| home.path().join(name));
    std::fs::create_dir_all(me.join(".nook")).unwrap();
    std::fs::create_dir(&other).unwrap();
    symlink(me.join(".nook"), other.join(".nook")).unwrap();
    let linked = home.path().join("linked");
    symlink(&me, &linked).unwrap();

    let open = |home: &Path| find(None, Some(home.into()), false, || Ok(Some(me.clone())));
    for home in [&me, &other, &linked] {
        open(home).unwrap_err();
    }
}

#[test]
fn without_a_home_or_a_known_user_it_says_so_or_goes_on() {
    for home in [None, Some("me".into())] {
        let error = find(None, home, true, || Ok(None)).unwrap_err();
        assert!(error.to_string().contains("set HOME"), "{error}");
    }
    let home = || Some(PathBuf::from("/home/me"));
    let unknown = find(None, home(), false, || Ok(None));
    assert_eq!(unknown.unwrap(), Path::new("/home/me/.nook"));
    let fails = || Err(Error::other("no answer"));
    find(None, home(), false, fails).unwrap_err();
}

#[test]
fn the_system_knows_the_home_without_the_environment() {
    let home = home_of_user().unwrap().expect("this user is known");
    assert!(home.is_absolute(), "{}", home.display());
}
