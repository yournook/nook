//! What counts as solved. The way from the agent to that is in
//! `service/scheduler/follow/tests/solve.rs`.

use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

use nook_protocol::event::BuiltOn;
use nook_test_support::{TempHome, TestRepo, isolate_git};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::{
    Entry, MARKER, OpenConflict, Sides, Unmerged, files_left, left_unmerged, marked, not_changed,
    not_solved, note_never_text, unmerged, unsolved,
};
use crate::records::task::history::History;
use crate::repository::git::git;
use crate::repository::task_git::TaskGit;
use crate::run::earlier::event::UpdateConflict;
use crate::run::earlier::event::samples::{sample_base_conflict, sample_built_on};

fn blocks(text: &str) -> Vec<String> {
    let found = marked(text.as_bytes(), MARKER).into_iter();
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
        // The second line is one of a side.
        (
            "<<<<<<< a\n<<<<<<<< x\n=======\n>>>>>>> b\n",
            vec!["<<<<<<< a\n<<<<<<<< x\n=======\n>>>>>>> b\n"],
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

/// A text in which many lines are like markers of this `length`, or of the next one.
fn text(length: usize) -> impl Strategy<Value = String> {
    let sign = select(vec!["<", "=", ">", "|"]);
    let like_a_marker = (sign, length..=length + 1, select(vec!["", " a", "x"]));
    let line = prop_oneof![
        like_a_marker.prop_map(|(sign, length, rest)| sign.repeat(length) + rest),
        "[ab]?",
    ];
    let end = select(vec!["\n", "\r\n"]);
    (vec(line, 0..4), end, any::<bool>())
        .prop_map(|(lines, end, is_ended)| lines.join(end) + if is_ended { end } else { "" })
}

proptest! {
    // Each starts Git.
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn what_git_could_not_merge_has_a_block_that_no_side_had(
        (length, texts) in (1..10_usize).prop_flat_map(|length| {
            (Just(length), [text(length), text(length), text(length)])
        }),
    ) {
        let home = TempHome::new();
        let names = ["ours", "base", "theirs"];
        for (name, text) in names.iter().zip(&texts) {
            fs::write(home.path().join(name), text).unwrap();
        }
        let size = format!("--marker-size={length}");
        let merged = git(home.path(), ["merge-file", "-p", &size]).args(names).output().unwrap();

        // It ends with the number of conflicts, or with 255.
        let conflicts = merged.status.code().unwrap();
        prop_assert!(conflicts < 128, "{merged:?}");
        let [ours, _, theirs] = texts.map(|text| marked(text.as_bytes(), length));
        let mut found = marked(&merged.stdout, length);
        found.retain(|block| !ours.contains(block) && !theirs.contains(block));
        prop_assert!(conflicts == 0 || !found.is_empty(), "{merged:?}");
    }
}

fn file(object: &str) -> Entry {
    Entry::new("100644", object)
}

/// What is unmerged at `path`, which is new on both sides.
fn sides(path: &str, entries: [Option<Entry>; 2]) -> Unmerged {
    let sides = Sides {
        entries,
        ..Sides::default()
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

/// Git writes shorter ones only into the files with the attribute.
#[test]
fn a_block_with_short_markers_counts_if_an_attribute_makes_them_short() {
    let it = Conflicting::new();
    let none = Unmerged::new();
    let short = "<<<<< HEAD\nmine\n=====\ntheirs\n>>>>> main\n";
    assert_eq!(it.left_with(short, &none), [""; 0]);
    for (value, expected) in [
        ("=5", vec!["code"]),
        ("=6", vec![]),
        ("=9", vec![]),
        ("=0", vec![]),
        ("=x", vec![]),
        ("", vec![]),
    ] {
        let attributes = format!("code conflict-marker-size{value}\n");
        it.repo.write(".gitattributes", &attributes);
        assert_eq!(it.left_with(short, &none), expected, "{value}");
        // Whoever solves it can have a heading with a line below it.
        assert_eq!(it.left_with("both\n=====\n", &none), [""; 0], "{value}");
        assert_eq!(it.left_with(BLOCK, &none), ["code"], "{value}");
    }
}

/// The next agent and the user are told only about those that are left.
#[test]
fn a_file_that_is_solved_is_not_named_anymore() {
    let mut it = Conflicting::new();
    it.conflict.not_asked = Some("the project is stopped".to_owned());
    let commit = it.commit_with(BLOCK);
    let left = not_solved(it.repo.path(), &it.conflict, &commit, &Unmerged::new());
    let left = left.unwrap().unwrap();
    assert_eq!(left.files, ["code"]);
    assert_eq!(left.left_in, Some(commit));
    assert_eq!(left.not_asked, None, "that was before somebody merged it");
}

#[test]
fn a_file_without_markers_is_not_solved_as_long_as_it_is_what_git_left() {
    let it = Conflicting::new();
    let gone = || Some(file(&it.blob("nook/1:gone")));
    for (path, entries, text, expected) in [
        // One side deleted it, and Git left that of the other one there.
        ("gone", [gone(), None], "x\n", vec!["gone"]),
        ("gone", [None, gone()], "y\n", vec!["gone"]),
        // Somebody took it away.
        ("away", [Some(file("aa")), None], "z\n", vec![]),
        ("away", [None, Some(file("aa"))], "xx\n", vec![]),
        // Both gave it another name.
        ("away", [None, None], "yy\n", vec![]),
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
            is_there: true,
        };
        let left = Unmerged::from([("code".to_owned(), left)]);
        let found = it.left_with(&texts[0], &left);
        assert_eq!(found, expected, "{is_never_text} {ends:?}");
        // Git never leaves that of the other side if the task has one, so somebody chose it.
        for text in [&*texts[1], "both\n"] {
            let found = it.left_with(text, &left);
            assert_eq!(found, [""; 0], "{is_never_text} {ends:?} {text:?}");
        }
    }
}

/// The commit does not have an ignored file that the task had deleted, and nobody took it away.
#[test]
fn a_file_that_git_left_beside_the_commit_is_not_solved() {
    let it = Conflicting::new();
    for (entries, expected) in [
        ([None, Some(file("aa"))], vec!["away"]),
        ([None, None], vec![]),
    ] {
        let mut left = sides("away", entries);
        left.get_mut("away").unwrap().is_there = true;
        assert_eq!(it.left_with("both\n", &left), expected);
    }
}

/// Git merges it by itself then, so it says nothing about the content.
#[test]
fn another_mode_solves_no_conflict_about_what_is_in_a_file() {
    let it = Conflicting::new();
    let [mine, theirs] = ["nook/1:code", "main:code"].map(|of| it.blob(of));
    let entries = [Entry::new("100755", &mine), file(&theirs)];
    let mut left = sides("code", entries.map(Some));
    left.get_mut("code").unwrap().is_never_text = true;
    assert_eq!(it.left_with("mine\n", &left), ["code"]);
}

/// Only whether it can be executed is in conflict then.
#[test]
fn a_file_with_the_same_text_on_both_sides_has_no_markers_that_somebody_took_out() {
    let it = Conflicting::new();
    it.commit_with("same\n");
    let same = it.blob("HEAD:code");
    let entries = |modes: [&str; 2]| {
        let entries = modes.map(|mode| Some(Entry::new(mode, &same)));
        sides("code", entries)
    };
    let as_left = entries(["100644", "100755"]);
    assert_eq!(it.left_with("same\n", &as_left), ["code"]);
    // Somebody chose the mode of the other side.
    let chosen = entries(["100755", "100644"]);
    assert_eq!(it.left_with("same\n", &chosen), [""; 0]);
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
    // Git merges as text if nobody has said what a name stands for.
    assert_eq!(never_text(), ["binary", "none"]);
    it.repo.git(&["config", "merge.default", "own"]);
    assert_eq!(never_text(), ["binary", "none"]);
    it.repo.git(&["config", "merge.own.driver", "false"]);
    assert_eq!(never_text(), ["binary", "none", "own", "plain"]);
    it.repo.git(&["config", "merge.default", "text"]);
    assert_eq!(never_text(), ["binary", "none", "own"]);
}

/// Without that, the side of the task would count as what somebody chose.
#[test]
fn what_is_unmerged_is_known_with_whether_git_merges_it_as_text() {
    let it = Conflicting::new();
    it.repo.write(".git/info/attributes", "code -merge\n");
    let mut merge = Command::new("git");
    merge.args(["-c", "user.name=mika", "-c", "user.email=mika@example.com"]);
    merge.args(["merge", "main"]).current_dir(it.repo.path());
    let output = crate::system::spawn::output(isolate_git(&mut merge)).unwrap();
    assert!(!output.status.success(), "{output:?}");
    let git = TaskGit::open(it.repo.path(), it.repo.path().join(".git/other-index")).unwrap();
    let left = left_unmerged(&git).unwrap();
    assert!(left.contains_key("code"), "{output:?}");
    assert!(left["code"].is_never_text && !left["test"].is_never_text);
}

/// The commit from before has no merge, so nothing of it is left there.
#[test]
fn a_commit_without_the_merge_has_the_whole_conflict_again() {
    let it = Conflicting::new();
    let open = OpenConflict {
        conflict: UpdateConflict {
            left_in: Some("c0ffee".to_owned()),
            ..it.conflict.clone()
        },
        left: Unmerged::new(),
    };
    let commit = it.commit_with("mine again\n");
    let left = unsolved(it.repo.path(), &History::new(), &commit, &open).unwrap();
    let expected = UpdateConflict {
        commit,
        left_in: None,
        ..it.conflict.clone()
    };
    assert_eq!(left, Some(expected));
}

#[test]
fn only_a_submodule_is_a_directory_in_the_worktree() {
    let it = Conflicting::new();
    it.repo.write("dir/file", "x\n");
    let (file, module) = (file("aa"), Entry::new("160000", "aa"));
    let is_at = |entry: &Entry| {
        ["code", "dir", "nowhere"].map(|path| entry.is_at(&it.repo.path().join(path)))
    };
    assert_eq!(is_at(&file), [true, false, false]);
    assert_eq!(is_at(&module), [false, true, false]);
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
    // Also if the other side has a file of text.
    let text = || Some(file(&it.blob("main:code")));
    for (at, (entries, expected)) in [
        ([as_link(), text()], vec!["link"]),
        ([None, as_link()], vec!["link"]),
        ([text(), as_link()], vec![]),
    ]
    .into_iter()
    .enumerate()
    {
        let left = it.left_with(&format!("{at}\n"), &unmerged(entries));
        assert_eq!(left, expected, "{at}");
    }
    // Also if the task has the file of text, and Git left that.
    let mine = file(&it.blob(&format!("{}:code", it.conflict.commit)));
    let entries = [mine, Entry::new("120000", "aa")].map(Some);
    assert_eq!(it.left_with("mine\n", &sides("code", entries)), ["code"]);
    // One side deleted it, and somebody decided for something new.
    let theirs = Some(Entry::new("120000", "aa"));
    assert_eq!(it.left_with("3\n", &unmerged([None, theirs])), [""; 0]);
    fs::remove_file(&link).unwrap();
    symlink(BLOCK, &link).unwrap();
    assert_eq!(it.left_with("4\n", &unmerged([None, None])), [""; 0]);
}

/// Nothing in a later commit says that Git had it as unmerged.
#[test]
fn a_file_that_was_not_solved_stays_that_until_it_changes() {
    let it = Conflicting::new();
    let before = it.commit_with("theirs\n");
    let repo = it.repo.path();
    let left = |before: &str, now: &str| {
        let mut conflict = it.conflict.clone();
        // Nobody has the last one, because one side deleted it.
        conflict.files = ["code", "gone", "away"].map(str::to_owned).to_vec();
        not_changed(repo, &conflict, before, now).unwrap()
    };
    let every = ["code", "gone", "away"];
    assert_eq!(left(&before, &before), every);
    // As it is recorded before the commit that has it.
    let tree = it.blob(&format!("{before}^{{tree}}"));
    assert_eq!(left(&tree, &before), every);
    let now = it.commit_with("both\n");
    assert_eq!(left(&before, &now), ["gone", "away"]);
    // Only its mode was in conflict, so nothing else can solve that.
    it.repo.git(&["update-index", "--chmod=+x", "gone"]);
    it.repo.git(&["commit", "-q", "-m", "can be executed"]);
    assert_eq!(left(&before, &it.repo.head()), ["away"]);
    it.repo.delete("gone").write("away", "x\n");
    let now = it.commit_with("both\n");
    assert_eq!(left(&before, &now), [""; 0]);
    // Nobody can tell what was there.
    assert_eq!(left(&"0123456789".repeat(4), &now), every);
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
