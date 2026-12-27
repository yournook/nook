use nook_test_support::TempHome;

use super::{CUT, End, Fault, FixPlan, LONGEST_FIX, Said, are_the_same, last_lines, with_added};
use crate::pull_request::Comment;

#[test]
fn a_confirmed_fix_is_compared_without_the_order_and_the_jobs_in_the_names() {
    let failed = |name: &str| Fault::CheckFailed {
        name: name.to_owned(),
    };
    let cut = |name: &str, times| Fault::CheckCutOff {
        name: name.to_owned(),
        times,
    };
    let same = |found: &[Fault], confirmed: &[Fault]| are_the_same(found.to_vec(), confirmed);
    let (build, test) = (failed("build"), failed("test"));
    let both = [build.clone(), test.clone()];
    assert!(same(&[test.clone(), build.clone()], &both));
    assert!(same(&[failed("test (job 7)")], &[failed("test")]));
    assert!(same(&[cut("test (no job)", 1)], &[cut("test", 1)]));
    // Something else in brackets is a part of the name.
    assert!(!same(&[failed("test (linux)")], &[failed("test (mac)")]));
    assert!(!same(&[cut("test", 2)], &[cut("test", 1)]));
    assert!(!same(std::slice::from_ref(&test), &both));
    assert!(!same(&both, &[test]));
    // Two failed checks of one name are two.
    let two = [failed("test (job 1)"), failed("test (job 2, 2)")];
    assert!(same(
        &[failed("test (job 8)"), failed("test (job 9)")],
        &two
    ));
    assert!(!same(&two, &both));
    assert!(!same(&two[..1], &two));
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
    // Each line has 5 bytes before it.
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
    assert!(!all.contains("Nook cut"), "{all}");

    let two = said.text(one + CUT.len() + "mika:\n\n> second".len());
    let end = format!("mika:\n\n> second{CUT}mika:\n\n> third ää");
    assert!(two.contains(&end) && !two.contains("first"), "{two}");
    assert!(two.contains("These are not all of them."), "{two}");

    let last = said.text(one);
    assert!(last.contains("> third ää"), "{last}");
    assert!(!last.contains("Nook cut") && !last.contains("second"));
    for room in [0, CUT.len() + 5] {
        let none = said.text(room);
        assert!(none.contains("there is no room for them here"), "{none}");
    }
}

#[test]
fn what_the_user_adds_comes_last_and_has_a_heading() {
    let plan = FixPlan {
        faults: Vec::new(),
        pull_request: None,
        prompt: "Fix it.\n".to_owned(),
        ignored_comments: 0,
        as_of: 0,
    };
    assert_eq!(
        plan.prompt_with("Say fixed.\n"),
        "Fix it.\n\n## What the user asks for now\n\nSay fixed."
    );
}
