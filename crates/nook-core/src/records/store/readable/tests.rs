use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::{TempHome, TestRepo};
use rusqlite::Connection;

use super::ensure_readable;
use crate::records::store::{EventStore, VERSION};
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
    for (version, is_readable) in [(VERSION, true), (VERSION - 1, false), (VERSION + 1, false)] {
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
