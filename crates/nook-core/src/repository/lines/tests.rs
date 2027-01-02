use nook_test_support::{TempHome, TestRepo};

use super::{LONGEST, Moves, NEAR, read};

fn repo(home: &TempHome) -> TestRepo {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    repo
}

/// The lines `1` to `count`, each with a word of its own.
fn numbered(count: u32) -> Vec<String> {
    (1..=count).map(|line| format!("line {line}")).collect()
}

fn moves(before: &[String], after: &[String]) -> Moves {
    let home = TempHome::new();
    let repo = repo(&home);
    let commit = |lines: &[String]| {
        repo.write("a dir/ä.txt", &(lines.join("\n") + "\n"));
        repo.commit("lines")
    };
    let [before, after] = [commit(before), commit(after)];
    Moves::between(repo.path(), &before, &after, "a dir/ä.txt").unwrap()
}

#[test]
fn a_line_is_read_from_the_commit() {
    let home = TempHome::new();
    let repo = repo(&home);
    let long = "x".repeat(LONGEST + 1);
    repo.write("a.txt", &format!("one\r\n  two\n{long}"));
    let first = repo.commit("first");
    repo.write("a.txt", "other\n");
    repo.commit("second");
    let read = |line| read(repo.path(), &first, "a.txt", line).unwrap();
    assert_eq!(read(0), None);
    assert_eq!(read(1).as_deref(), Some("one"));
    assert_eq!(read(2).as_deref(), Some("  two"));
    assert_eq!(read(3).map(|it| it.len()), Some(LONGEST));
    assert_eq!(read(4), None);
    let missing = super::read(repo.path(), &first, "b.txt", 1).unwrap_err();
    assert!(missing.to_string().contains("b.txt"), "{missing}");
}

#[test]
fn a_line_that_stays_goes_with_what_changes_above_it() {
    let before = numbered(30);
    let mut after = before.clone();
    // Three lines more after line 4, two lines less at line 10, and one that says something else.
    after.splice(4..4, ["a", "b", "c"].map(str::to_owned));
    after.drain(12..14);
    after[20] = "changed".to_owned();
    let moves = moves(&before, &after);
    for (line, now) in [
        (1, Some(1)),
        (4, Some(4)),
        (5, Some(8)),
        (9, Some(12)),
        (10, None),
        (11, None),
        (12, Some(13)),
        (19, Some(20)),
        (20, None),
        (21, Some(22)),
        (30, Some(31)),
    ] {
        let says = format!("line {line}");
        let found = now.map(|now| after[now as usize - 1].clone());
        assert!(found.is_none_or(|found| found == says), "{line}");
        assert_eq!(moves.same(line), now, "{line}");
        assert_eq!(moves.follow(line, &says), now, "{line}");
    }
}

#[test]
fn a_line_that_is_written_again_near_its_place_is_the_same_one() {
    let mut before = numbered(60);
    before[9] = "}".to_owned();
    let mut after = before.clone();
    after[9] = "other".to_owned();
    // It is indented now, and there twice.
    after[14] = "    }".to_owned();
    after[12] = "  }".to_owned();
    let moves = moves(&before, &after);
    assert_eq!(moves.same(10), None);
    assert_eq!(moves.follow(10, "}"), Some(13), "the nearest one");
    assert_eq!(moves.follow(10, "]"), None);
}

#[test]
fn a_line_far_away_is_another_one_and_so_is_a_blank_one() {
    for (far, found) in [(NEAR, true), (NEAR + 1, false)] {
        let before = numbered(60);
        let mut after = before.clone();
        after[9] = String::new();
        after[9 + far as usize] = "line 10".to_owned();
        let moves = moves(&before, &after);
        let expected = found.then_some(10 + far);
        assert_eq!(moves.follow(10, "line 10"), expected, "{far}");
        assert_eq!(moves.follow(10, " "), None);
    }
}

#[test]
fn a_file_that_is_gone_or_binary_has_none_of_its_lines() {
    let home = TempHome::new();
    let repo = repo(&home);
    for path in ["gone.txt", "binary.txt", "same.txt"] {
        repo.write(path, "one\ntwo\n");
    }
    let before = repo.commit("before");
    std::fs::remove_file(repo.path().join("gone.txt")).unwrap();
    repo.write("binary.txt", "one\ntwo\n\0");
    let after = repo.commit("after");
    for (path, now) in [
        ("gone.txt", None),
        ("binary.txt", None),
        ("same.txt", Some(2)),
    ] {
        let moves = Moves::between(repo.path(), &before, &after, path).unwrap();
        assert_eq!(moves.follow(2, "two"), now, "{path}");
    }
}
