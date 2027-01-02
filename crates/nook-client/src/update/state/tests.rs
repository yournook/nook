use std::fs;

use nook_test_support::TempHome;

use super::*;

const DAY: u64 = 24 * 60 * 60;

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

#[test]
fn it_is_asked_again_after_a_day_or_if_the_clock_was_ahead() {
    let is_due = |asked_at, now| {
        let state = State {
            asked_at,
            ..State::default()
        };
        let (found, after) = state.look(version("0.1.0"), now);
        let asked = if found.is_due { Some(now) } else { asked_at };
        assert_eq!(after.asked_at, asked);
        found.is_due
    };
    assert!(is_due(None, 5));
    assert!(!is_due(Some(5), 5));
    assert!(!is_due(Some(5), 5 + DAY - 1));
    assert!(is_due(Some(5), 5 + DAY));
    assert!(is_due(Some(5), 4));
}

#[test]
fn only_a_newer_version_is_told_and_once_for_each_answer() {
    let own = version("0.2.0");
    for (newest, is_newer) in [("0.1.9", false), ("0.2.0", false), ("0.2.1", true)] {
        let state = State {
            asked_at: Some(5),
            newest: Some(version(newest)),
            ..State::default()
        };
        let (found, after) = state.look(own, 5);
        assert_eq!(found.newer, is_newer.then(|| version(newest)));
        assert_eq!(after.look(own, 5).0.newer, None, "{newest} again");
    }
}

#[test]
fn an_answer_is_kept_for_the_next_command_and_a_damaged_file_is_as_none() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    look(&nook, now).unwrap_err();
    assert!(!home.nook_dir().exists(), "no directory was created");
    fs::create_dir(home.nook_dir()).unwrap();
    let found = |newer: Option<&str>, is_due| Found {
        newer: newer.map(version),
        is_due,
    };

    assert_eq!(look(&nook, now).unwrap(), found(None, true));
    assert_eq!(look(&nook, now).unwrap(), found(None, false));
    keep_answer(&nook, version("99.0.0"), None).unwrap();
    assert_eq!(look(&nook, now).unwrap(), found(Some("99.0.0"), false));
    assert_eq!(look(&nook, now).unwrap(), found(None, false));
    keep_answer(&nook, version("99.0.0"), None).unwrap();
    keep_answer(&nook, version("9.0.0"), None).unwrap();
    assert_eq!(look(&nook, now).unwrap(), found(Some("9.0.0"), false));

    fs::write(nook.update_check(), "{").unwrap();
    assert_eq!(look(&nook, now).unwrap(), found(None, true));
    assert_eq!(look(&nook, now).unwrap(), found(None, false));
}

#[test]
fn only_a_file_that_is_not_there_is_as_none() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path().join("none"));
    assert_eq!(read(&nook).unwrap(), State::default());
    let file = home.path().join("file");
    fs::write(&file, "").unwrap();
    assert!(read(&NookDir::new(file)).is_err(), "it is no directory");
}

#[test]
fn a_command_does_not_wait_for_another_one_that_looks() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir(home.nook_dir()).unwrap();
    let other = super::open(&nook).unwrap();
    other.lock().unwrap();

    assert_eq!(look(&nook, UNIX_EPOCH).unwrap(), Found::default());
}

#[test]
fn a_version_for_later_is_not_told_of_but_the_next_one_is() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir(home.nook_dir()).unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let told = || look(&nook, now).unwrap().newer;
    keep_answer(&nook, version("99.0.0"), None).unwrap();

    hide(&nook, version("99.0.0")).unwrap();

    assert_eq!(told(), None);
    keep_answer(&nook, version("99.0.0"), None).unwrap();
    assert_eq!(told(), None, "the same answer again");
    keep_answer(&nook, version("99.0.1"), None).unwrap();
    assert_eq!(told(), Some(version("99.0.1")));
}

#[test]
fn the_notes_of_a_version_stay_until_there_are_others_and_are_not_endless() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir(home.nook_dir()).unwrap();
    let notes = |of: &str| {
        let state = read(&nook).unwrap();
        state.notes_of(version(of)).map(str::to_owned)
    };
    keep_answer(&nook, version("99.0.0"), Some("Faster")).unwrap();
    keep_answer(&nook, version("99.0.0"), None).unwrap();
    assert_eq!(notes("99.0.0").as_deref(), Some("Faster"));

    keep_answer(&nook, version("99.0.1"), None).unwrap();
    assert_eq!(notes("99.0.1"), None, "they are of another version");

    let endless = "ä".repeat(MAX_NOTES + 1);
    keep_answer(&nook, version("99.0.1"), Some(&endless)).unwrap();
    assert_eq!(notes("99.0.1").unwrap().chars().count(), MAX_NOTES);
}

#[test]
fn a_command_and_a_screen_do_not_both_ask() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir(home.nook_dir()).unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

    assert!(take_question(&nook, now).unwrap());

    assert!(!take_question(&nook, now).unwrap());
    assert!(!look(&nook, now).unwrap().is_due);
    assert!(take_question(&nook, now + ASK_EVERY).unwrap());
}

#[test]
fn after_a_question_without_an_answer_the_next_one_is_due_in_an_hour() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir(home.nook_dir()).unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    assert!(take_question(&nook, now).unwrap());

    keep_failure(&nook, now).unwrap();

    let second = Duration::from_secs(1);
    assert!(!take_question(&nook, now + ASK_AGAIN_AFTER - second).unwrap());
    assert!(take_question(&nook, now + ASK_AGAIN_AFTER).unwrap());
}

#[test]
fn a_command_tells_of_what_an_update_has_found_only_if_that_is_news() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir(home.nook_dir()).unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let told = || look(&nook, now).unwrap().newer;
    keep_answer(&nook, version("99.0.1"), Some("Faster")).unwrap();
    assert_eq!(told(), Some(version("99.0.1")));

    keep_newest(&nook, version("99.0.1")).unwrap();

    assert_eq!(told(), None);
    assert!(read(&nook).unwrap().notes_of(version("99.0.1")).is_some());
    // The other one was withdrawn.
    keep_newest(&nook, version("99.0.0")).unwrap();
    assert_eq!(told(), Some(version("99.0.0")));
}
