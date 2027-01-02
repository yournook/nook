use nook_test_support::TempHome;

use super::{
    CUT, End, Fault, LONGEST_FIX, READ_LIMIT, Said, are_the_same, gate_log, last_lines, with_added,
    without_time,
};
use crate::records::pull_request::Comment;
use crate::records::status::{CheckReport, StepLog};
use crate::run::check::event::samples::sample_result;

#[test]
fn a_confirmed_fix_is_compared_without_the_order() {
    let failed = |name: &str| Fault::CheckFailed {
        name: name.to_owned(),
    };
    let (build, test) = (failed("build"), failed("test"));
    let both = [build.clone(), test.clone()];
    assert!(are_the_same(&[test.clone(), build.clone()], &both));
    assert!(!are_the_same(std::slice::from_ref(&test), &both));
    assert!(!are_the_same(&both, std::slice::from_ref(&test)));
    let twice = [test.clone(), test.clone(), build.clone()];
    assert!(!are_the_same(&twice, &[test, build.clone(), build]));
}

#[test]
fn what_was_added_after_the_plan_comes_last_and_the_text_stays_short_enough() {
    let planned = "Fix it.\n\n## Log\n\na test\n";
    let added = |text: &'static str| with_added(planned, [text].into_iter()).unwrap();
    let told = format!("{planned}\n## What the user asks for now\n\ntest");
    assert_eq!(added("test\n"), told);
    assert_eq!(with_added(planned, [].into_iter()).unwrap(), planned);

    let longest = "x".repeat(LONGEST_FIX);
    assert!(with_added(&longest, [].into_iter()).is_ok());
    assert!(with_added(&(longest + "x"), [].into_iter()).is_err());
}

#[test]
fn a_log_gets_the_room_that_there_is_in_whole_lines_and_says_what_is_missing() {
    let text = "ä first\nsecond\n\nlast";
    for (room, kept) in [
        (100, text),
        (38, text),
        (37, "second\n\nlast"),
        (25, "second\n\nlast"),
        (24, "\nlast"),
        (9, "last"),
        (8, "ast"),
        (5, ""),
        (0, ""),
    ] {
        assert_eq!(last_lines(text, room), kept, "{room}");
    }
    assert_eq!(last_lines("aä", 6), "");

    let home = TempHome::new();
    let path = home.path().join("log");
    std::fs::write(&path, "first\nlast\n").unwrap();
    let log = End::read("log", &path, 100).unwrap();
    assert_eq!(log.told(100), "\n\nIts log:\n\n    first\n    last");
    let cut = log.told(9);
    assert!(cut.contains("was cut") && cut.ends_with(".\n\n    last"));
    let none = log.told(0);
    let is_named = none.contains(&path.display().to_string());
    assert!(is_named && none.contains("There is no room for its log here."));
}

#[test]
fn of_the_comments_the_last_ones_fit_and_the_one_before_is_cut_where_that_shows() {
    let comments = ["first", "second", "third"].map(|body| Comment {
        author: "mika".to_owned(),
        body: format!("{body} {}", "ä".repeat(100)),
        by_member: true,
        path: None,
        line: None,
    });
    let said = Said {
        comments: comments.iter().collect(),
        lines: Vec::new(),
        ignored: 0,
        has_more: false,
    };
    let one = "mika:\n\n> third ".len() + 200 + 2;
    let all = said.text(1024);
    assert!(all.contains("> first") && !all.contains("not all of them"));
    assert!(!all.contains("nook cut"), "{all}");

    let two = said.text(one + CUT.len() + "mika:\n\n> second".len());
    let end = format!("mika:\n\n> second{CUT}mika:\n\n> third ää");
    assert!(two.contains(&end) && !two.contains("first"), "{two}");
    assert!(two.contains("These are not all of them."), "{two}");

    let last = said.text(one);
    assert!(last.contains("> third ää"), "{last}");
    assert!(!last.contains("nook cut") && !last.contains("second"));
    for room in [0, CUT.len() + 5] {
        let none = said.text(room);
        assert!(none.contains("there is no room for them here"), "{none}");
    }
}

#[test]
fn a_line_that_begins_where_the_log_is_cut_stays_whole() {
    let home = TempHome::new();
    let path = home.path().join("log");
    let read = |text: &str, limit| {
        std::fs::write(&path, text).unwrap();
        let end = End::read("log", &path, limit).unwrap();
        (end.text, end.is_cut)
    };
    assert_eq!(read("one\ntwo\nsix", 7), ("two\nsix".to_owned(), true));
    assert_eq!(read("one\ntwo\nsix", 6), ("six".to_owned(), true));
    assert_eq!(read("one\ntwo\nsix", 11).1, false);
}

#[test]
fn a_log_is_cut_if_it_is_longer_than_what_is_read_of_it() {
    let home = TempHome::new();
    let path = home.path().join("log");
    let limit = usize::try_from(READ_LIMIT).unwrap();
    // The blank end counts for the limit, and is not shown.
    for (length, text, is_cut) in [
        (limit, "one\ntwo", false),
        (limit + 1, "two", true),
        (limit + 2, "two", true),
    ] {
        let mut log = b"one\ntwo".to_vec();
        log.resize(length, b'\n');
        std::fs::write(&path, log).unwrap();
        let end = End::read("log", &path, limit).unwrap();
        assert_eq!((&*end.text, end.is_cut), (text, is_cut), "{length}");
    }
}

#[test]
fn only_the_time_of_github_is_left_out_of_a_line() {
    let time = "2026-01-02T03:04:05.1234567Z";
    assert_eq!(without_time(&format!("{time} error: no")), "error: no");
    for line in [
        "the_name_of_a_test_that_is_long failed",
        "THE_NAME_OF_A_TEST_IN_A_TO_Z failed",
        "2026_is_the_name_of_a_long_test failed",
        "2026Z failed",
    ] {
        assert_eq!(without_time(line), line);
    }
}

#[test]
fn an_empty_log_of_a_gate_is_not_mentioned() {
    let home = TempHome::new();
    let log = |name: &str, text: &str| {
        let path = home.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let check = CheckReport {
        step: "check-1".to_owned(),
        run: 1,
        command: None,
        result: sample_result(),
    };
    let logs = [StepLog {
        step: check.step.clone(),
        run: 1,
        name: "test".to_owned(),
        stdout: log("stdout", "it failed\n"),
        stderr: log("stderr", "\n"),
        ended: true,
    }];
    let about = gate_log(&logs, &check, 1000);
    let names: Vec<_> = about.logs.iter().map(|log| log.name).collect();
    assert_eq!(names, ["standard output"]);
}
