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
    // A start that neither ran nor was taken back.
    let starts = Talk {
        follows: Some(Followed {
            talk: Box::new(Talk::new(1)),
            said: vec![],
        }),
        ..Talk::new(2)
    };
    let talk = Some(Talk::new(2));
    for (copy, talk, is_removed, is_unfinished, is_empty) in [
        (None, None, false, false, true),
        (Some(at.clone()), None, false, false, false),
        (None, talk.clone(), false, false, false),
        (Some(at.clone()), talk.clone(), false, false, false),
        (Some(at.clone()), Some(ran), false, true, false),
        (Some(at.clone()), Some(starts), false, true, false),
        (Some(making), talk.clone(), false, true, false),
        (Some(moving), talk.clone(), false, true, false),
        (Some(at.clone()), talk, true, true, false),
        (None, None, true, true, true),
    ] {
        let is_at = copy == Some(at.clone());
        // It counts for the second project of a group as for the first one.
        let others = if is_empty {
            vec![]
        } else {
            vec![("api", None)]
        };
        let of_app = copy.into_iter().map(|copy| ("app", Some(copy)));
        let copies = others.into_iter().chain(of_app).map(|(name, state)| {
            let copy = Copied {
                state,
                ..Copied::default()
            };
            (name.parse().unwrap(), copy)
        });
        let record = Record {
            copies: copies.collect(),
            talk,
            is_removed,
            ..Record::default()
        };
        assert_eq!(record.is_unfinished(), is_unfinished, "{record:?}");
        assert_eq!(record.is_empty(), is_empty, "{record:?}");
        let app = record.copies.get(&app());
        let commit = app.and_then(Copied::commit);
        assert_eq!(commit, is_at.then_some("c0f1"), "{record:?}");
        // The lead does not read what Nook has just found out to be missing.
        let missing = app.map(|app| Copied {
            missing: Some("it is gone".to_owned()),
            ..app.clone()
        });
        assert_eq!(missing.as_ref().and_then(Copied::commit), None);
    }
}

fn app() -> ProjectName {
    "app".parse().unwrap()
}

#[test]
fn the_conversations_before_a_removal_are_not_about_the_next_project() {
    for (first, is_removed, number, expected) in [
        (0, false, 1, true),
        (3, false, 2, false),
        (3, false, 3, true),
        (3, false, 4, true),
        // The removal is not finished yet.
        (0, true, 1, false),
        (3, true, 4, false),
    ] {
        let record = Record {
            first,
            is_removed,
            ..Record::default()
        };
        let is_of_it = record.is_of_this_project(number);
        assert_eq!(is_of_it, expected, "{number}: {record:?}");
    }
}

#[test]
fn the_changes_into_which_copies_are_moved_are_those_of_one_conversation() {
    let mut record = Record::default();
    let moving = |conversation, change| State::Moving {
        conversation,
        change,
        found: Found::Paths(vec![]),
        to: None,
        stuck: None,
    };
    for (name, state) in [
        ("api", moving(1, 4)),
        ("app", moving(2, 5)),
        ("web", moving(1, 6)),
    ] {
        record.copy_mut(&name.parse().unwrap()).state = Some(state);
    }
    assert_eq!(record.moving(1).collect::<Vec<_>>(), [4, 6]);
    assert_eq!(record.moving(2).collect::<Vec<_>>(), [5]);
}

/// A project and a group can have the same name.
#[test]
fn the_records_of_projects_and_of_groups_are_told_apart() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path().to_owned());
    let leads = [LeadKey::Project(app()), LeadKey::Group(app().into())];
    for (lead, last) in leads.iter().zip([1, 2]) {
        let record = Record {
            last,
            ..Record::default()
        };
        record.write(&nook.lead_record(lead)).unwrap();
    }
    let read = Record::read_all(&nook).into_iter();
    let read: Vec<_> = read.map(|(lead, record)| (lead, record.last)).collect();
    assert_eq!(read, leads.into_iter().zip([1, 2]).collect::<Vec<_>>());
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
fn a_conversation_in_which_nothing_ran_gives_the_one_before_back() {
    let first = Talk {
        agent: "claude".to_owned(),
        has_message: true,
        ..Talk::new(1)
    };
    let mut record = Record {
        last: 1,
        talk: Some(first.clone()),
        said: vec!["Before.".to_owned()],
        ..Record::default()
    };
    assert_eq!(record.take_back(), None);
    assert_eq!(record.talk, Some(first.clone()), "it follows none");

    // The numbers can have gaps.
    let said = vec!["Because.".to_owned(), "It is kept.".to_owned()];
    record.begin_anew(4, said);
    assert_eq!((record.last, record.conversation()), (4, 4));
    assert_eq!(record.said, ["Before.", "Because.", "It is kept."]);
    assert_eq!(record.take_back(), Some(4));
    assert_eq!((record.last, &record.talk), (1, &Some(first)));
    assert_eq!(record.said, ["Before."]);

    // Whoever cleared a conversation does not get it back, whatever there is to say.
    record.talk = None;
    record.begin_anew(2, vec!["The file was gone.".to_owned()]);
    assert_eq!(record.take_back(), None);
    assert_eq!(record.talk, Some(Talk::new(2)));
}

#[test]
fn the_end_of_the_next_program_is_news_again() {
    let leader = Leader {
        pgid: 7,
        started: None,
        mark: None,
    };
    let process = ProcessGroupStarted::new(leader.clone(), "b007".to_owned(), None);
    let before = Followed {
        talk: Box::new(Talk::new(1)),
        said: vec![],
    };
    let mut talk = Talk {
        is_over: true,
        follows: Some(before.clone()),
        ..Talk::new(2)
    };
    talk.begin(leader, "b007".to_owned());
    assert_eq!(talk.follows, Some(before), "it does not run yet");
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
    fs::create_dir(home.path().join("leads")).unwrap();
    fs::write(nook.leads_of("group"), "no directory").unwrap();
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
    assert!(Record::read(&file).unwrap().copies.is_empty());

    let refused = |why: &str| {
        let error = describe(&Record::read(&file).unwrap_err());
        let begins = format!("could not read {}, ", file.display());
        assert!(error.starts_with(&begins), "{error}");
        assert!(error.contains(why), "{error}");
    };
    let later = "{\"copies\":{\"app\":{\"state\":{\"later\":{}}}}}";
    fs::write(&file, later).unwrap();
    refused("unknown variant");
    assert_eq!(fs::read_to_string(&file).unwrap(), later);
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
    record.note(&file, &app(), making("one")).unwrap();
    let read = Record::read(&file).unwrap();
    assert_eq!(read.state(&app()), making("one").as_ref());

    fs::remove_file(&file).unwrap();
    fs::create_dir_all(file.join("in the way")).unwrap();
    let error = record.note(&file, &app(), making("two")).unwrap_err();
    let expected = format!("could not write {}", file.display());
    assert_eq!(error.to_string(), expected);
    assert_eq!(record.state(&app()), making("one").as_ref());
}

#[test]
fn a_conversation_that_is_given_up_has_its_end_recorded() {
    let [first, second, third] = [1, 2, 3].map(crate::event::from_millis);
    let mut record = Record {
        last: 1,
        talk: Some(Talk::new(1)),
        ..Record::default()
    };
    assert!(!record.end_earlier(first), "there is none before it");
    record.begin_anew(2, vec![]);
    assert!(record.ended.is_empty(), "it can still be taken back");
    assert!(record.end_earlier(first));
    assert_eq!(record.conversation(), 2);
    assert_eq!(record.ended, [(1, 1)].into());

    // Both are over if the new one ends before it has begun.
    record.begin_anew(3, vec![]);
    record.end_talk(second);
    assert_eq!(record.talk, None);
    assert_eq!(record.ended, [(1, 1), (2, 2), (3, 2)].into());
    record.end_talk(third);
    assert_eq!(record.ended.len(), 3);
}
