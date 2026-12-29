//! What counts as solved. The way from the agent to that is in `scheduler/follow/tests/solve.rs`.

use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::{TempHome, TestRepo};

use super::{Entry, Sides, Unmerged, files_left, marked, not_changed, note_never_text, unmerged};
use crate::earlier::event::UpdateConflict;
use crate::earlier::event::samples::{sample_base_conflict, sample_built_on};
use crate::event::BuiltOn;
use crate::task_git::TaskGit;

fn blocks(text: &str) -> Vec<String> {
    let found = marked(text.as_bytes()).into_iter();
    found.map(|it| String::from_utf8(it).unwrap()).collect()
}

#[test]
fn only_a_complete_block_at_the_beginning_of_lines_counts() {
    let block = "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> main\n";
    let bare = "<<<<<<<\n=======\n>>>>>>>";
    for (text, expected) in [
        ("", vec![]),
        (block, vec![block]),
        // The end of the file can have no line end.
        (bare, vec![bare]),
        // With the common version, as `merge.conflictStyle` can ask for it.
        (
            "<<<<<<< a\nx\n||||||| b\ny\n=======\nz\n>>>>>>> c\n",
            vec!["<<<<<<< a\nx\n||||||| b\ny\n=======\nz\n>>>>>>> c\n"],
        ),
        (
            "<<<<<<< a\r\n=======\r\n>>>>>>> b\r\n",
            vec!["<<<<<<< a\r\n=======\r\n>>>>>>> b\r\n"],
        ),
        // As `conflict-marker-size` can ask for it.
        (
            "<<<<<<<< a\n=======\n========\n>>>>>>> x\n>>>>>>>> b\n",
            vec!["<<<<<<<< a\n=======\n========\n>>>>>>> x\n>>>>>>>> b\n"],
        ),
        ("<<<<<< a\n======\n>>>>>> b\n", vec![]),
        // One part is missing, or the order is another one.
        ("<<<<<<< a\n>>>>>>> b\n", vec![]),
        ("=======\n>>>>>>> b\n", vec![]),
        ("<<<<<<< a\n=======\n", vec![]),
        ("=======\n<<<<<<< a\n>>>>>>> b\n", vec![]),
        (">>>>>>> b\n=======\n<<<<<<< a\n", vec![]),
        // Not at the beginning of a line, or not such a line.
        (" <<<<<<< a\n=======\n>>>>>>> b\n", vec![]),
        ("<<<<<<< a\n ======= \n>>>>>>> b\n", vec![]),
        ("<<<<<<<< a\n=======\n>>>>>>> b\n", vec![]),
        ("<<<<<<< a\n========\n>>>>>>> b\n", vec![]),
        ("<<<<<<< a\n=======\n>>>>>>>> b\n", vec![]),
    ] {
        assert_eq!(blocks(text), expected, "{text:?}");
    }
}

#[test]
fn each_block_counts_also_one_in_another_one() {
    let inner = "<<<<<<< c\n1\n=======\n2\n>>>>>>> d\n";
    let outer = format!("<<<<<<< a\n{inner}=======\n3\n>>>>>>> b\n");
    assert_eq!(blocks(&outer), [outer.as_str(), inner]);
    let two = format!("{inner}between\n{}", inner.replace('1', "5"));
    assert_eq!(blocks(&two).len(), 2);
    // The line without an end is one of a side.
    let open = "<<<<<<< a\n<<<<<<< x\n=======\n>>>>>>> b\n";
    assert_eq!(blocks(open), ["<<<<<<< x\n=======\n>>>>>>> b\n"]);
    let open = "<<<<<<< a\n=======\n<<<<<<< x\n>>>>>>> b\n";
    assert_eq!(blocks(open), [open]);
}

fn file(object: &str) -> Entry {
    Entry::new("100644", object)
}

/// What is unmerged at `path`, which is new on both sides.
fn sides(path: &str, entries: [Option<Entry>; 2]) -> Unmerged {
    let sides = Sides {
        entries,
        common: None,
        is_never_text: false,
    };
    Unmerged::from([(path.to_owned(), sides)])
}

#[test]
fn the_sides_of_what_is_unmerged_are_read_by_their_stage() {
    let entries = [
        "100644 aa 1\tboth",
        "100644 bb 2\tboth",
        "100644 cc 3\tboth",
        "100644 aa 1\tours is gone",
        "100644 cc 3\tours is gone",
        "100644 aa 1\tboth are gone",
    ]
    .map(str::to_owned);
    let expected = [
        ("both", [Some(file("bb")), Some(file("cc"))]),
        ("ours is gone", [None, Some(file("cc"))]),
        ("both are gone", [None, None]),
    ];
    let expected = expected.into_iter().flat_map(|(path, it)| sides(path, it));
    let mut expected: Unmerged = expected.collect();
    for sides in expected.values_mut() {
        sides.common = Some(file("aa"));
    }
    assert_eq!(unmerged(&entries), Some(expected));
    for unexpected in ["100644 aa 4\tx", "100644 aa 2 x", "100644 aa\tx"] {
        assert_eq!(unmerged(&[unexpected.to_owned()]), None, "{unexpected}");
    }
}

const BLOCK: &str = "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> main\n";
const ON_PURPOSE: &str = "<<<<<<< one\na\n=======\nb\n>>>>>>> two\n";

/// A repository with a conflict in `code`, `kept` and `gone`. Each side has a file `test` with a
/// block that somebody wants there.
struct Conflicting {
    _home: TempHome,
    repo: TestRepo,
    conflict: UpdateConflict,
}

impl Conflicting {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "base\n").write("gone", "base\n");
        repo.write("test", "base\n").commit("base");
        repo.git(&["checkout", "-q", "-b", "nook/1"]);
        repo.write("code", "mine\n").write("gone", "mine\n");
        let mine = repo.write("test", ON_PURPOSE).commit("mine");
        repo.git(&["checkout", "-q", "main"]);
        repo.write("code", "theirs\n").delete("gone");
        let theirs = repo.write("test", "theirs\n").commit("theirs");
        repo.git(&["checkout", "-q", "nook/1"]);
        let conflict = UpdateConflict {
            commit: mine,
            built_on: BuiltOn {
                start: theirs,
                ..sample_built_on()
            },
            files: ["code", "gone", "test"].map(str::to_owned).to_vec(),
            ..sample_base_conflict()
        };
        Self {
            _home: home,
            repo,
            conflict,
        }
    }

    /// The files that are not solved after a commit in which `code` has this text.
    fn left_with(&self, code: &str, unmerged: &Unmerged) -> Vec<String> {
        let commit = self.commit_with(code);
        let left = files_left(self.repo.path(), &self.conflict, &commit, unmerged).unwrap();
        left.into_iter().collect()
    }

    fn commit_with(&self, code: &str) -> String {
        self.repo.write("code", code).git(&["add", "--all"]);
        self.repo
            .git(&["commit", "-q", "--allow-empty", "-m", "solved"]);
        self.repo.head()
    }

    fn blob(&self, of: &str) -> String {
        self.repo.git(&["rev-parse", of])
    }
}

#[test]
fn a_block_counts_only_in_a_file_of_the_conflict_and_if_no_side_had_it() {
    let it = Conflicting::new();
    let none = Unmerged::new();
    // The file `test` has one all the time, and nobody asks about this file.
    it.repo.write("other", BLOCK);
    assert_eq!(it.left_with("both\n", &none), [""; 0]);
    assert_eq!(it.left_with(BLOCK, &none), ["code"]);
    // Whoever puts the block of a side into another file of the conflict has not made a new one.
    assert_eq!(it.left_with(ON_PURPOSE, &none), [""; 0]);
    it.repo.write("test", BLOCK);
    assert_eq!(it.left_with("both\n", &none), ["test"]);
    // Git can have named a file in another way, or the conflict is that of another merge.
    it.repo.write("test", ON_PURPOSE);
    let other = sides("other", [None, None]);
    assert_eq!(it.left_with("both\n\n", &other), ["other"]);
}

#[test]
fn a_file_without_markers_that_is_as_a_side_had_it_is_not_solved() {
    let it = Conflicting::new();
    let gone = Some(file(&it.blob("nook/1:gone")));
    for (path, entries, text, expected) in [
        // The other side deleted it, and Git left it there.
        ("gone", [gone, None], "x\n", vec!["gone"]),
        // It is gone as one side wanted it, and so nobody has decided either.
        ("away", [Some(file("aa")), None], "y\n", vec!["away"]),
        // Both gave it another name.
        ("away", [None, None], "z\n", vec![]),
    ] {
        let left = it.left_with(text, &sides(path, entries));
        assert_eq!(left, expected, "{path} {text:?}");
    }
}

/// Whoever takes the markers out has decided, also if one side is what is left then.
#[test]
fn a_file_of_text_is_solved_if_one_side_is_thrown_away() {
    let it = Conflicting::new();
    // Git looks for a zero byte only at the beginning.
    let late = "x".repeat(8000) + "\0";
    for (ends, is_never_text, expected) in [
        (["", "", ""], false, vec![]),
        (["", "", ""], true, vec!["code"]),
        (["\0", "", ""], false, vec!["code"]),
        (["", "\0", ""], false, vec!["code"]),
        // Both sides made text of it.
        (["", "", "\0"], false, vec!["code"]),
        ([&*late, &*late, &*late], false, vec![]),
    ] {
        let [ours, theirs, common] = ends;
        let texts = [
            format!("mine\n{ours}"),
            format!("theirs\n{theirs}"),
            format!("common\n{common}"),
        ];
        let [ours, theirs, common] = texts.each_ref().map(|text| {
            it.commit_with(text);
            Some(file(&it.blob("HEAD:code")))
        });
        let left = Sides {
            entries: [ours, theirs],
            common,
            is_never_text,
        };
        let left = Unmerged::from([("code".to_owned(), left)]);
        for text in &texts[..2] {
            let found = it.left_with(text, &left);
            assert_eq!(found, expected, "{is_never_text} {ends:?}");
        }
        assert_eq!(it.left_with("both\n", &left), [""; 0]);
    }
}

/// Only whether it can be executed is in conflict then.
#[test]
fn a_file_with_the_same_text_on_both_sides_has_no_markers_that_somebody_took_out() {
    let it = Conflicting::new();
    it.commit_with("same\n");
    let same = it.blob("HEAD:code");
    let entries = ["100644", "100755"].map(|mode| Some(Entry::new(mode, &same)));
    assert_eq!(it.left_with("same\n", &sides("code", entries)), ["code"]);
}

#[test]
fn an_attribute_or_a_setting_can_keep_git_from_writing_markers() {
    let it = Conflicting::new();
    let git = TaskGit::open(it.repo.path(), it.repo.path().join(".git/other-index")).unwrap();
    let attributes = "none -merge\nbinary binary\nset merge\ntext merge=text\nown merge=own\n";
    it.repo.write(".gitattributes", attributes);
    let never_text = || {
        let paths = ["none", "binary", "set", "text", "own", "plain"];
        let mut unmerged: Unmerged = { paths.iter() }
            .flat_map(|path| sides(path, [None, None]))
            .collect();
        note_never_text(&git, &mut unmerged).unwrap();
        let never = unmerged
            .into_iter()
            .filter(|(_, sides)| sides.is_never_text);
        never.map(|(path, _)| path).collect::<Vec<_>>()
    };
    assert_eq!(never_text(), ["binary", "none", "own"]);
    it.repo.git(&["config", "merge.default", "own"]);
    assert_eq!(never_text(), ["binary", "none", "own", "plain"]);
}

/// Git writes no markers into a link either, and its target is not text to look for some in.
#[test]
fn a_link_is_solved_like_every_other_file_without_markers() {
    let it = Conflicting::new();
    let link = it.repo.path().join("link");
    let unmerged = |entries| sides("link", entries);
    symlink("mine", &link).unwrap();
    it.commit_with("both\n");
    let mine = it.blob("HEAD:link");
    let as_link = || Some(Entry::new("120000", &mine));
    // Whichever side has the link, and also if the other one has a file of text.
    let text = || Some(file(&it.blob("main:code")));
    for (at, entries) in [[as_link(), text()], [text(), as_link()]]
        .into_iter()
        .enumerate()
    {
        let left = it.left_with(&format!("{at}\n"), &unmerged(entries));
        assert_eq!(left, ["link"], "{at}");
    }
    // One side deleted it, and somebody decided for something new.
    let theirs = Some(Entry::new("120000", "aa"));
    assert_eq!(it.left_with("2\n", &unmerged([None, theirs])), [""; 0]);
    fs::remove_file(&link).unwrap();
    symlink(BLOCK, &link).unwrap();
    assert_eq!(it.left_with("3\n", &unmerged([None, None])), [""; 0]);
}

/// Nothing in a later commit says that Git had it as unmerged.
#[test]
fn a_file_that_was_not_solved_stays_that_until_it_changes() {
    let it = Conflicting::new();
    let before = it.commit_with("theirs\n");
    let repo = it.repo.path();
    let left = |before: Option<&str>, now: &str| {
        let mut conflict = it.conflict.clone();
        // Nobody has the last one, because one side deleted it.
        conflict.files = ["code", "gone", "away"].map(str::to_owned).to_vec();
        not_changed(repo, &conflict, before, now).unwrap()
    };
    let every = ["code", "gone", "away"];
    assert_eq!(left(Some(&before), &before), every);
    let now = it.commit_with("both\n");
    assert_eq!(left(Some(&before), &now), ["gone", "away"]);
    it.repo.delete("gone").write("away", "x\n");
    let now = it.commit_with("both\n");
    assert_eq!(left(Some(&before), &now), [""; 0]);
    // Nobody can tell what was there.
    assert_eq!(left(None, &now), every);
    assert_eq!(left(Some(&"0123456789".repeat(4)), &now), every);
}

/// A rebase by a person and a cleanup of Git take the commit of before away. Nobody could commit
/// anything anymore if that was an error.
#[test]
fn a_side_that_the_repository_does_not_have_anymore_has_no_blocks() {
    let mut it = Conflicting::new();
    it.conflict.commit = "0123456789".repeat(4);
    let none = Unmerged::new();
    assert_eq!(it.left_with("both\n", &none), ["test"]);
}
