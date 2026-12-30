use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nook_agent::Printed;
use nook_protocol::event::SessionReported;
use nook_test_support::TempHome;

use super::{Found, LINE_LIMIT, next_pause};

fn printed(records: &Path) -> Printed {
    Printed {
        session: |line| {
            let line = std::str::from_utf8(line).ok()?.trim_end();
            Some(line.strip_prefix("id: ")?.to_owned())
        },
        record: |records, session| Some(records.join(session)).filter(|path| path.exists()),
        records: records.to_owned(),
    }
}

/// What Nook finds with `output` as the output, after it found `before`.
fn look(home: &TempHome, before: Found, output: &str) -> Found {
    let file = home.path().join("output");
    fs::write(&file, output).unwrap();
    before.look(&printed(home.path()), &file)
}

#[test]
fn the_id_counts_once_its_line_is_complete_and_the_file_once_it_is_there() {
    let home = TempHome::new();
    let missing = home.path().join("missing");
    let nothing = Found::Nothing.look(&printed(home.path()), &missing);
    assert_eq!(nothing, Found::Nothing);
    for output in ["", "id: a"] {
        assert_eq!(look(&home, Found::Nothing, output), Found::Nothing);
    }
    let session = look(&home, Found::Nothing, "id: a\nid: b\n");
    assert_eq!(session, Found::Session("a".to_owned()));
    let reported = |transcript: Option<PathBuf>| SessionReported {
        session: "a".to_owned(),
        transcript,
    };
    assert_eq!(session.to_report(), Some(reported(None)));
    assert_eq!(look(&home, session.clone(), ""), session);

    let record = home.path().join("a");
    fs::write(&record, "").unwrap();
    let all = look(&home, session, "");
    assert_eq!(all, Found::All(Some(reported(Some(record)))));
    assert_eq!(look(&home, all.clone(), "id: b\n"), all);
}

#[test]
fn only_the_first_line_counts_and_only_the_start_of_a_long_one() {
    let home = TempHome::new();
    let none = |output: &str| {
        let found = look(&home, Found::Nothing, output);
        assert_eq!(found, Found::All(None));
        assert_eq!(found.to_report(), None);
    };
    none("hello\nid: a\n");
    let limit = usize::try_from(LINE_LIMIT).unwrap();
    none(&"x".repeat(limit));
    assert_eq!(
        look(&home, Found::Nothing, &"x".repeat(limit - 1)),
        Found::Nothing
    );
}

#[test]
fn news_that_could_not_be_recorded_are_news_again() {
    let session = Found::Session("a".to_owned());
    let nothing = || Found::Nothing;
    assert_eq!(session.clone().recorded(nothing(), |_| false), nothing());
    assert_eq!(session.clone().recorded(nothing(), |_| true), session);
    let never = |_| panic!("there is nothing new to record");
    assert_eq!(session.clone().recorded(session.clone(), never), session);
    assert_eq!(
        Found::All(None).recorded(nothing(), never),
        Found::All(None)
    );
}

#[test]
fn the_wait_gets_longer_until_there_is_news() {
    let (nothing, session) = (Found::Nothing, Found::Session("a".to_owned()));
    let millis = Duration::from_millis;
    for (pause, now, expected) in [
        (100, &nothing, 200),
        (4000, &nothing, 5000),
        (5000, &nothing, 5000),
        (4000, &session, 100),
    ] {
        assert_eq!(next_pause(millis(pause), &nothing, now), millis(expected));
    }
}

#[test]
fn an_output_that_cannot_be_read_now_is_looked_at_again_unless_it_is_no_file() {
    let home = TempHome::new();
    let file = home.path().join("output");
    symlink(&file, &file).unwrap();
    for (path, expected) in [
        (file.as_path(), Found::Nothing),
        (home.path(), Found::All(None)),
    ] {
        let found = Found::Nothing.look(&printed(home.path()), path);
        assert_eq!(found, expected);
    }
}
