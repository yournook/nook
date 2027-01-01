use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::{TempHome, TestRepo};
use rusqlite::Connection;

use super::{ensure_readable, ensure_readable_with, is_too_new, newer};
use crate::records::store::convert::tests::{MADE_UP, write_older};
use crate::records::store::{EventStore, Stores, VERSION, convert};
use crate::repository::project::ProjectName;
use crate::system::error::describe;
use crate::system::paths::NookDir;

#[test]
fn only_a_database_of_the_own_version_is_readable_and_none_is_changed() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    ensure_readable(&nook).unwrap();
    for name in ["app", "web"] {
        let repo = TestRepo::init(home.path().join(name));
        home.register_project(name, repo.path());
    }
    ensure_readable(&nook).unwrap();
    let web: ProjectName = "web".parse().unwrap();
    assert!(!nook.database(&web).exists(), "none was created");

    drop(EventStore::create(&nook, &web).unwrap());
    for (version, is_readable) in [
        (VERSION, true),
        (convert::FIRST - 1, false),
        (VERSION + 1, false),
    ] {
        let conn = Connection::open(nook.database(&web)).unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();

        let readable = ensure_readable(&nook);

        assert_eq!(readable.is_ok(), is_readable, "{version}: {readable:?}");
        let after: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(after, version);
    }
}

#[test]
fn a_database_that_cannot_be_looked_up_is_not_taken_for_none() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let repo = TestRepo::init(home.path().join("app"));
    home.register_project("app", repo.path());
    let database = nook.database(&"app".parse().unwrap());
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    symlink(&database, &database).unwrap();

    let error = describe(&ensure_readable(&nook).unwrap_err());

    assert!(error.contains(database.to_str().unwrap()), "{error}");
}

#[test]
fn a_database_that_the_daemon_will_convert_is_readable_and_has_a_copy_afterwards() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let databases = ["app", "web"].map(|name| {
        let repo = TestRepo::init(home.path().join(name));
        home.register_project(name, repo.path());
        let database = nook.database(&name.parse().unwrap());
        write_older(&database);
        database
    });
    let content = || databases.each_ref().map(|path| fs::read(path).unwrap());
    let before = content();

    ensure_readable_with(&nook, MADE_UP).unwrap();

    ensure_readable(&nook).unwrap_err();
    assert!(content() == before, "a database has changed");
    assert_eq!(newer(&nook).unwrap(), []);

    for name in ["app", "web"] {
        let project = name.parse().unwrap();
        let stores = Stores::with_steps(nook.clone(), MADE_UP);
        drop(stores.open(&project).unwrap());
    }
    let [app, web] = databases.each_ref().map(|path| path.parent().unwrap());
    let found = || -> Vec<_> {
        let newer = newer(&nook).unwrap().into_iter();
        newer.map(|one| (one.dir, one.copied.is_some())).collect()
    };
    assert_eq!(found(), [(app.to_owned(), true), (web.to_owned(), true)]);

    fs::remove_file(convert::copy_of(&databases[0])).unwrap();
    // As if an earlier nook had converted this one.
    let conn = Connection::open(&databases[1]).unwrap();
    let earlier = VERSION - 1;
    conn.pragma_update(None, "user_version", earlier).unwrap();
    assert_eq!(found(), [(app.to_owned(), false)]);
}

/// Who goes back to nook 0.1.0 is told how by what that says, so its words never change.
#[test]
fn a_refusal_because_of_the_own_version_is_known_by_its_words() {
    let of_0_1_0 = |version| {
        format!(
            "the database /x/nook.db has schema version {version}, but this nook supports up to \
             60; upgrade nook"
        )
    };
    assert!(is_too_new(&of_0_1_0(VERSION)));
    assert!(!is_too_new(&of_0_1_0(VERSION + 1)));
    assert!(!is_too_new("the database /x/nook.db was not made by nook"));
}
