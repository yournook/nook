use std::fs;
use std::time::{Duration, UNIX_EPOCH};

use nook_test_support::TempHome;

use super::{Found, State, Version, keep_answer, look};
use crate::system::paths;
use crate::system::paths::NookDir;

const DAY: u64 = 24 * 60 * 60;

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

#[test]
fn the_first_release_does_not_know_that_its_data_can_be_elsewhere() {
    assert!(!version("0.1.0").knows_data_dir());
    assert!(version("0.1.1").knows_data_dir());
    assert!(version("1.0.0").knows_data_dir());
}

#[test]
fn versions_are_compared_by_their_numbers() {
    let mut versions = ["0.10.0", "1.0.0", "0.9.1", "0.9.0"].map(version);
    versions.sort();
    let sorted = versions.map(|version| version.to_string());
    assert_eq!(sorted, ["0.9.0", "0.9.1", "0.10.0", "1.0.0"]);
    for wrong in ["", "1.2", "1.2.3.4", "v1.2.3", "1.2.3-rc.1"] {
        let error = wrong.parse::<Version>().unwrap_err().to_string();
        assert!(error.contains("is not a version"), "{error}");
    }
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
            is_told: false,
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
    paths::create(&nook).unwrap();
    let found = |newer: Option<&str>, is_due| Found {
        newer: newer.map(version),
        is_due,
    };

    assert_eq!(look(&nook, now).unwrap(), found(None, true));
    assert_eq!(look(&nook, now).unwrap(), found(None, false));
    keep_answer(&nook, version("99.0.0")).unwrap();
    assert_eq!(look(&nook, now).unwrap(), found(Some("99.0.0"), false));
    assert_eq!(look(&nook, now).unwrap(), found(None, false));
    keep_answer(&nook, version("99.0.0")).unwrap();
    keep_answer(&nook, version("9.0.0")).unwrap();
    assert_eq!(look(&nook, now).unwrap(), found(Some("9.0.0"), false));

    fs::write(nook.update_check(), "{").unwrap();
    assert_eq!(look(&nook, now).unwrap(), found(None, true));
    assert_eq!(look(&nook, now).unwrap(), found(None, false));
}

#[test]
fn a_command_does_not_wait_for_another_one_that_looks() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    paths::create(&nook).unwrap();
    let other = super::open(&nook).unwrap();
    other.lock().unwrap();

    assert_eq!(look(&nook, UNIX_EPOCH).unwrap(), Found::default());
}
