use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn open(dir: &TempDir) -> Result<Computers> {
    Computers::open(&dir.path().join("computers"))
}

#[test]
fn a_computer_uses_another_one_as_a_device_and_remembers_it() {
    let fake = Fake::new();
    let host = fake.host();
    let dir = tempfile::tempdir().unwrap();
    let here = open(&dir).unwrap();
    assert_eq!(here.all(), []);
    let record = here.pair(&invitation(&host), "My other Mac").unwrap();
    assert_eq!(record.name, "My Mac");
    assert_eq!(host.devices()[0].name, "My other Mac");
    assert!(matches!(open(&dir), Err(Error::InUse { .. })));
    drop(here);

    // With the same key, or the other computer would not let it in.
    let here = open(&dir).unwrap();
    assert_eq!(here.all(), std::slice::from_ref(&record));
    let way = here.way_to(record.key).unwrap();
    let mut connection = ready(way.connect().unwrap());
    assert_eq!(connection.request(&Request::Ping).unwrap(), Response::Pong);

    for file in fs::read_dir(dir.path().join("computers")).unwrap() {
        let file = file.unwrap();
        let mode = file.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", file.path().display());
    }
}

#[test]
fn one_that_is_paired_again_is_there_once_and_one_that_is_removed_stays_away() {
    let (first, second) = (Fake::new(), Fake::new());
    let (first, second) = (first.host(), second.host());
    let dir = tempfile::tempdir().unwrap();
    let here = open(&dir).unwrap();
    let of_first = here.pair(&invitation(&first), "a").unwrap();
    let of_second = here.pair(&invitation(&second), "a").unwrap();
    here.pair(&invitation(&first), "b").unwrap();
    let keys = |here: &Computers| here.all().iter().map(|it| it.key).collect::<Vec<_>>();
    assert_eq!(keys(&here), [of_first.key, of_second.key]);

    let way = here.way_to(of_first.key).unwrap();
    here.remove(of_first.key).unwrap();
    assert_eq!(keys(&here), [of_second.key]);
    assert!(here.way_to(of_first.key).is_none());
    // What is still open hears of something new, and does not bring it back.
    way.connect().unwrap();
    assert_eq!(keys(&here), [of_second.key]);
    drop((here, way));
    assert_eq!(keys(&open(&dir).unwrap()), [of_second.key]);
}

#[test]
fn another_address_of_the_computer_is_kept() {
    let fake = Fake::new();
    let host = fake.host();
    let dir = tempfile::tempdir().unwrap();
    let here = open(&dir).unwrap();
    let mut record = here.pair(&invitation(&host), "a").unwrap();
    record.hosts = vec!["127.0.0.1".to_owned()];
    record.name = "before".to_owned();
    here.0.note(&record);
    assert_eq!(here.all(), std::slice::from_ref(&record));
    here.way_to(record.key).unwrap().connect().unwrap();
    assert_eq!(here.all()[0].name, "My Mac");
    drop(here);
    assert_eq!(open(&dir).unwrap().all()[0].name, "My Mac");
}

#[test]
fn what_cannot_be_kept_holds_until_the_end_of_the_app() {
    let fake = Fake::new();
    let host = fake.host();
    let dir = tempfile::tempdir().unwrap();
    let here = open(&dir).unwrap();
    // Nothing can take the place of a directory that is not empty.
    fs::create_dir_all(dir.path().join("computers/computers.json/x")).unwrap();
    let paired = here.pair(&invitation(&host), "a");
    assert!(matches!(paired, Err(Error::NotSaved { .. })));
    assert_eq!(here.all().len(), 1);
    drop(here);
    fs::remove_dir_all(dir.path().join("computers/computers.json")).unwrap();
    assert_eq!(open(&dir).unwrap().all(), []);
}
