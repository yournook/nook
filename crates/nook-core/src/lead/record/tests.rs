use std::os::unix::fs::symlink;

use nook_test_support::TempHome;

use super::*;
use crate::logging::logged;
use crate::recovery::event::Leader;

#[test]
fn a_record_says_whether_something_went_on_and_whether_anything_is_left() {
    let commit = || "c0f1".to_owned();
    let at = State::At {
        commit: commit(),
        same_file: vec![],
    };
    let making = State::Making {
        to: commit(),
        from: None,
    };
    let moving = State::Moving {
        conversation: 1,
        change: 1,
        found: Found::Paths(vec![]),
        to: None,
        stuck: None,
    };
    let leader = Leader {
        pgid: 7,
        started: None,
        mark: None,
    };
    let ran = Talk {
        process: Some(ProcessGroupStarted::new(leader, "b007".to_owned(), None)),
        ..Talk::new(2)
    };
    let talk = Some(Talk::new(2));
    for (copy, talk, is_removed, is_unfinished, is_empty) in [
        (None, None, false, false, true),
        (Some(at.clone()), None, false, false, false),
        (None, talk.clone(), false, false, false),
        (Some(at.clone()), talk.clone(), false, false, false),
        (Some(at.clone()), Some(ran), false, true, false),
        (Some(making), talk.clone(), false, true, false),
        (Some(moving), talk.clone(), false, true, false),
        (Some(at.clone()), talk, true, true, false),
        (None, None, true, true, true),
    ] {
        let is_at = copy == Some(at.clone());
        let record = Record {
            copy,
            talk,
            is_removed,
            ..Record::default()
        };
        assert_eq!(record.is_unfinished(), is_unfinished, "{record:?}");
        assert_eq!(record.is_empty(), is_empty, "{record:?}");
        assert_eq!(record.commit(), is_at.then_some("c0f1"), "{record:?}");
    }
}

#[test]
fn what_is_found_belongs_to_the_conversation_or_to_the_last_one() {
    let mut record = Record::default();
    // Something can be in the copy although the record is gone.
    assert_eq!(record.conversation(), 1);
    record.last = 3;
    assert_eq!(record.conversation(), 3);
    record.talk = Some(Talk::new(2));
    assert_eq!(record.conversation(), 2);
}

#[test]
fn the_end_of_the_next_program_is_news_again() {
    let leader = Leader {
        pgid: 7,
        started: None,
        mark: None,
    };
    let process = ProcessGroupStarted::new(leader, "b007".to_owned(), None);
    let mut talk = Talk {
        is_over: true,
        ..Talk::new(1)
    };
    talk.begin(process.clone());
    assert_eq!((talk.process, talk.is_over), (Some(process), false));
}

#[test]
fn a_person_is_told_everything_once() {
    let mut record = Record::default();
    for sentence in ["One.", "Two.", "One."] {
        record.say(sentence);
    }
    assert_eq!(record.said, ["One.", "Two."]);
}

#[test]
fn what_the_leads_left_is_unknown_if_nobody_can_list_them() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path().to_owned());
    let (records, log) = logged(|| Record::read_all(&nook));
    assert!(records.is_empty() && log.is_empty(), "{log}");
    fs::write(nook.leads(), "no directory").unwrap();
    let (records, log) = logged(|| Record::read_all(&nook));
    assert!(records.is_empty());
    assert!(
        log.contains("could not find out what the leads left"),
        "{log}"
    );
}

#[test]
fn a_record_that_cannot_be_read_is_named_and_stays() {
    let home = TempHome::new();
    let file = home.path().join("lead.json");
    assert_eq!(Record::read(&file).unwrap().copy, None);

    let refused = |why: &str| {
        let error = describe(&Record::read(&file).unwrap_err());
        let begins = format!("could not read {}, ", file.display());
        assert!(error.starts_with(&begins), "{error}");
        assert!(error.contains(why), "{error}");
    };
    fs::write(&file, "{\"copy\":{\"later\":{}}}").unwrap();
    refused("unknown variant");
    assert_eq!(fs::read(&file).unwrap(), b"{\"copy\":{\"later\":{}}}");
    fs::remove_file(&file).unwrap();
    // A disk that is away does not mean that nobody has talked with the lead.
    symlink("nowhere", &file).unwrap();
    refused("cannot be followed");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    refused("directory");
}

#[test]
fn a_record_that_cannot_be_written_stays_as_it_was() {
    let home = TempHome::new();
    let file = home.path().join("lead/lead.json");
    let making = |to: &str| {
        let to = to.to_owned();
        Some(State::Making { to, from: None })
    };
    let mut record = Record::default();
    record.note(&file, making("one")).unwrap();
    assert_eq!(Record::read(&file).unwrap().copy, making("one"));

    fs::remove_file(&file).unwrap();
    fs::create_dir_all(file.join("in the way")).unwrap();
    let error = record.note(&file, making("two")).unwrap_err().to_string();
    assert_eq!(error, format!("could not write {}", file.display()));
    assert_eq!(record.copy, making("one"));
}
