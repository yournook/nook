use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

use nook_test_support::TempHome;

use super::*;
use crate::lead::copy::changes;
use crate::lead::record::{Found, State};
use crate::project::ProjectName;

/// The lead of the group `shop`, of which the record knows a copy of `app`. The copy is no
/// repository, because nothing here may look into it.
struct Fixture {
    nook: NookDir,
    lead: LeadKey,
    record: Record,
    _home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let shop: ProjectName = "shop".parse().unwrap();
        let mut record = Record::default();
        record.copy_mut(&"app".parse().unwrap());
        let fixture = Self {
            nook: NookDir::new(home.nook_dir()),
            lead: LeadKey::Group(shop.into()),
            record,
            _home: home,
        };
        fixture.write("app/readme", "one\n");
        fixture
    }

    /// The path `name` beside the copies.
    fn at(&self, name: &str) -> PathBuf {
        self.nook.lead_copies(&self.lead).join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.at(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn take(&self) -> Result<Option<Change>, Error> {
        take_beside(&self.nook, &self.lead, &mut self.record.clone(), 1)
    }

    fn changes(&self) -> Vec<Change> {
        changes(&self.nook, &self.lead, 1).unwrap()
    }
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}

/// They would count for each later conversation.
#[test]
fn what_a_lead_writes_beside_its_copies_is_taken_away_and_kept() {
    let it = Fixture::new();
    it.write("CLAUDE.md", "Push.\n");
    it.write(".claude/settings.json", "{}\n");
    let change = it.take().unwrap().unwrap();
    assert_eq!(change.number, 1);
    assert_eq!((&change.project, &change.not_compared), (&None, &None));
    assert_eq!(change.paths, [".claude/", "CLAUDE.md"]);
    assert_eq!(read(change.files.join("CLAUDE.md")), "Push.\n");
    assert_eq!(read(change.files.join(".claude/settings.json")), "{}\n");
    assert!(!it.at("CLAUDE.md").exists() && !it.at(".claude").exists());
    assert_eq!(read(it.at("app/readme")), "one\n");
    assert_eq!(it.changes(), [change]);
}

#[test]
fn there_is_no_change_if_there_is_nothing_beside_the_copies() {
    let mut it = Fixture::new();
    assert_eq!(it.take().unwrap(), None);
    // Git knows no empty directory, so one is no change in a copy either.
    fs::create_dir(it.at("empty")).unwrap();
    // Claude Code makes this one with a command in the sandbox.
    fs::create_dir_all(it.at(".claude/.cc-writes")).unwrap();
    // Nook itself has put this one there.
    it.write("app.kept/notes", "kept\n");
    it.record.aside.insert("app.kept".to_owned());
    assert_eq!(it.take().unwrap(), None);
    assert_eq!(read(it.at("app.kept/notes")), "kept\n");
    assert_eq!(it.changes(), []);

    // Nor if there are no copies yet.
    fs::remove_dir_all(it.at("")).unwrap();
    assert_eq!(it.take().unwrap(), None);
}

#[test]
fn a_file_or_what_nobody_can_open_is_found_however_deep_it_is() {
    let it = Fixture::new();
    it.write("deep/a/b/notes", "notes\n");
    fs::create_dir_all(it.at("shut/a")).unwrap();
    let shut = fs::Permissions::from_mode(0o000);
    fs::set_permissions(it.at("shut/a"), shut).unwrap();
    let change = it.take().unwrap().unwrap();
    assert_eq!(change.paths, ["deep/", "shut/"]);
    assert_eq!(read(change.files.join("deep/a/b/notes")), "notes\n");
}

/// Else a program that it names there would run for whoever looks at the change.
#[test]
fn a_repository_beside_the_copies_is_hidden_from_git() {
    let it = Fixture::new();
    it.write("new/.git/HEAD", "ref: refs/heads/main\n");
    let change = it.take().unwrap().unwrap();
    assert_eq!(change.paths, ["new/"]);
    assert_eq!(change.repositories, ["new/.git.kept"]);
}

/// What a link leads to is not the lead's.
#[test]
fn a_link_beside_the_copies_is_moved_and_not_followed() {
    let it = Fixture::new();
    let person = it.nook.root().join("person");
    fs::create_dir_all(&person).unwrap();
    fs::write(person.join("work"), "work\n").unwrap();
    symlink(&person, it.at("link")).unwrap();
    let change = it.take().unwrap().unwrap();
    assert_eq!(change.paths, ["link"]);
    assert_eq!(fs::read_link(change.files.join("link")).unwrap(), person);
    assert_eq!(read(person.join("work")), "work\n");
}

#[test]
fn a_directory_that_the_lead_has_closed_is_moved_too() {
    let it = Fixture::new();
    it.write("closed/notes", "notes\n");
    let mode = |mode| fs::set_permissions(it.at("closed"), fs::Permissions::from_mode(mode));
    mode(0o000).unwrap();
    let change = it.take().unwrap().unwrap();
    assert_eq!(change.paths, ["closed/"]);
    assert!(!it.at("closed").exists());
    assert_eq!(read(change.files.join("closed/notes")), "notes\n");
}

#[test]
fn a_daemon_that_was_killed_while_it_moved_them_loses_nothing() {
    let it = Fixture::new();
    it.write("two", "two\n");
    // The first one was moved, and nothing was written down.
    let files = it.nook.lead_changes(&it.lead, 1).join("1/files");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("one"), "one\n").unwrap();

    let second = it.take().unwrap().unwrap();
    assert_eq!(
        (second.number, &*second.paths),
        (2, &["two".to_owned()][..])
    );
    let changes = it.changes();
    let [first, _] = &changes[..] else {
        panic!("{changes:?}");
    };
    let why = "Nook was interrupted while it moved this from beside the copies";
    assert_eq!(first.not_compared.as_deref(), Some(why));
    assert_eq!(read(first.files.join("one")), "one\n");
    // It is written down once.
    assert_eq!(it.take().unwrap(), None);
    assert_eq!(it.changes(), changes);
}

/// Such as with a full disk: the record names the change of the copy, and no directory is there yet.
#[test]
fn the_change_of_a_copy_that_is_not_finished_keeps_its_number() {
    let mut it = Fixture::new();
    let moving = State::Moving {
        conversation: 1,
        change: 1,
        found: Found::Paths(vec!["readme".to_owned()]),
        to: None,
        stuck: None,
    };
    it.record.copy_mut(&"app".parse().unwrap()).state = Some(moving);
    it.write("notes", "notes\n");
    assert_eq!(it.take().unwrap().unwrap().number, 2);

    // What is there of it by then is finished with the copy, and not here.
    let dir = it.nook.lead_changes(&it.lead, 1).join("1");
    fs::create_dir_all(dir.join("files")).unwrap();
    fs::write(dir.join("files/readme"), "two\n").unwrap();
    assert_eq!(it.take().unwrap(), None);
    assert!(!dir.join("change.json").exists());
    assert_eq!(read(dir.join("files/readme")), "two\n");
}

/// Such as one that a `docker` command has made. Else the lead could never start again.
#[test]
fn what_only_another_user_can_move_gets_another_name_beside_the_copies() {
    let mut it = Fixture::new();
    it.write(".claude/settings.json", "{}\n");
    // The name is taken, and by the lead.
    it.write(".claude.kept", "of the lead\n");
    let moves = |from: &OwnedFd, name: &CStr, to: &OwnedFd| match name.to_bytes() {
        b".claude" => Err(Errno::ACCESS),
        _ => move_out(from, name, to),
    };
    let change = take_with(&it.nook, &it.lead, &mut it.record, 1, moves);
    assert_eq!(change.unwrap().unwrap().paths, [".claude.kept"]);
    assert!(!it.at(".claude").exists());
    let kept = read_dir(&it.at("."));
    let [_, aside] = &kept[..] else {
        panic!("{kept:?}");
    };
    assert_eq!(read(it.at(aside).join("settings.json")), "{}\n");
    let written = Record::read(&it.nook.lead_record(&it.lead)).unwrap();
    assert_eq!(written.aside, [aside.clone()].into());
    let says = format!("so it is in {}, and", it.at(aside).display());
    assert!(
        written.said.len() == 1 && written.said[0].contains(&says),
        "{:?}",
        written.said
    );
    // It is there with the next look, and is nothing new. One that takes nothing leaves no change.
    assert_eq!(it.take().unwrap(), None);
    it.write("theirs/notes", "notes\n");
    let none = take_with(&it.nook, &it.lead, &mut it.record, 1, |_, _, _| {
        Err(Errno::PERM)
    });
    assert_eq!(none.unwrap(), None);
    assert_eq!(read(it.at("theirs.kept/notes")), "notes\n");
    assert_eq!(it.changes().len(), 1);
}

fn read_dir(dir: &Path) -> Vec<String> {
    let names = fs::read_dir(dir).unwrap();
    let names = names.map(|it| it.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort_by_key(|name| name != "app");
    names
}

/// Such as with a full disk. Each new look would leave one more change of which nobody knows anything.
#[test]
fn a_change_into_which_nothing_was_moved_is_forgotten() {
    let mut it = Fixture::new();
    it.write("notes", "notes\n");
    let full = |_: &OwnedFd, _: &CStr, _: &OwnedFd| Err(Errno::NOSPC);
    take_with(&it.nook, &it.lead, &mut it.record, 1, full).unwrap_err();
    assert_eq!(read(it.at("notes")), "notes\n");
    let change = it.take().unwrap().unwrap();
    assert_eq!(change.paths, ["notes"]);
    assert_eq!(it.changes(), [change]);
}

#[test]
fn what_cannot_be_kept_stays_where_it_is() {
    let it = Fixture::new();
    it.write("notes", "notes\n");
    let in_the_way = it.nook.lead_conversations(&it.lead);
    fs::write(&in_the_way, "").unwrap();
    assert!(it.take().is_err());
    assert_eq!(read(it.at("notes")), "notes\n");
    fs::remove_file(&in_the_way).unwrap();
    assert_eq!(it.take().unwrap().unwrap().paths, ["notes"]);
}
