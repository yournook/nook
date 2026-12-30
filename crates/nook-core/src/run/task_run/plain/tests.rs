//! They protect `docs/task-model.md#the-base-branch-before-the-gates`.

use nook_test_support::{TempHome, TestRepo};

use super::*;

/// The path of each file of a commit with its text, or that of a submodule with its commit.
type Files<'a> = &'a [(&'a str, &'a str)];

const SUBMODULE: &str = "sub";
const IGNORE: &str = ".gitignore";
const ATTRIBUTES: &str = ".gitattributes";

/// What Git needs a filter for would only be written with it.
const RAN: &str = "ran";

struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let ran = home.path().join(RAN);
        let filter = format!("touch '{}'; cat", ran.display());
        for name in ["filter.lfs.smudge", "filter.lfs.clean"] {
            repo.git(&["config", name, &filter]);
        }
        // No commit has it.
        repo.write(ATTRIBUTES, "* filter=lfs\n");
        Self { home, repo }
    }

    /// A commit with exactly these files. Git changes none of them, as a person can do it too.
    fn commit(&self, files: Files<'_>) -> String {
        self.repo.git(&["read-tree", "--empty"]);
        for (path, text) in files {
            let entry = if *path == SUBMODULE {
                format!("160000,{},{path}", text.repeat(10))
            } else {
                self.repo.write(".git/file", text);
                let hash = ["hash-object", "-w", "--no-filters", ".git/file"];
                format!("100644,{},{path}", self.repo.git(&hash))
            };
            let add = ["update-index", "--add", "--cacheinfo", &entry];
            self.repo.git(&add);
        }
        let tree = self.repo.git(&["write-tree"]);
        self.repo.git(&["commit-tree", "-m", "files", &tree])
    }

    /// Whether the disk is one that takes upper and lower case for the same.
    fn ignores_case(self, does: bool) -> Self {
        let value = does.to_string();
        self.repo.git(&["config", "core.ignoreCase", &value]);
        self
    }

    /// Why the move from a commit with the files `before` to one with those `after` is left out.
    fn left_out(&self, before: Files<'_>, after: Files<'_>) -> Option<String> {
        let (before, after) = (self.commit(before), self.commit(after));
        let dir = self.home.path().join(&after);
        fs::create_dir(&dir).unwrap();
        let repo = self.repo.path().join(".git");
        let left_out = ensure_plain(&repo, &dir, &before, &after).err();
        fs::remove_dir_all(&dir).unwrap();
        left_out.map(|why| why.to_string())
    }
}

#[track_caller]
fn assert_left_out(cases: &[(Files<'_>, Files<'_>, Option<&str>)]) {
    assert_left_out_in(&Fixture::new(), cases);
}

#[track_caller]
fn assert_left_out_in(fixture: &Fixture, cases: &[(Files<'_>, Files<'_>, Option<&str>)]) {
    for (before, after, expected) in cases {
        let why = fixture.left_out(before, after);
        let is_right = match (&why, expected) {
            (Some(why), Some(expected)) => why.contains(expected),
            (None, None) => true,
            _ => false,
        };
        assert!(is_right, "{before:?} {after:?}: {why:?}");
    }
    assert!(!fixture.home.path().join(RAN).exists());
}

#[test]
fn a_merge_is_taken_in_if_git_just_writes_and_deletes_files() {
    assert_left_out(&[
        (&[("a", "x\n")], &[("a", "y\n"), ("b/two\nlines", "")], None),
        (&[("a", "x\n"), ("b", "")], &[("a", "x\n")], None),
        (&[("a", "x\n")], &[("a/b", "x\n")], None),
    ]);
}

/// Git leaves the files of a submodule as they are, so they would not match the merge.
#[test]
fn a_merge_that_moves_a_submodule_is_left_out() {
    let (none, one): (Files, Files) = (&[("a", "x\n")], &[("a", "x\n"), (SUBMODULE, "c0de")]);
    let says = Some("the merge changes a submodule");
    assert_left_out(&[
        (one, &[("a", "y\n"), (SUBMODULE, "c0de")], None),
        (one, &[("a", "x\n"), (SUBMODULE, "beef")], says),
        (none, one, says),
        (one, none, says),
    ]);
}

/// Nook commits every file that Git shows, also one with a password that was ignored before.
#[test]
fn a_merge_that_may_show_ignored_files_is_left_out() {
    const DEEP: &str = "deep/.gitignore";
    const CODE: (&str, &str) = ("code", "x\n");
    let says = Some("the merge changes a .gitignore");
    assert_left_out(&[
        (&[CODE], &[CODE, (IGNORE, "/a\n")], None),
        (&[(IGNORE, "/a\n")], &[(IGNORE, "/a\n/b\n")], None),
        (&[CODE], &[CODE, (IGNORE, "/a\n"), (DEEP, "/a\n")], None),
        (&[(IGNORE, "/a\n/b\n")], &[(IGNORE, "/a\n")], says),
        (&[(IGNORE, "/x*\n")], &[(IGNORE, "/x*\n!/xb\n")], says),
        (&[CODE], &[CODE, (DEEP, "\u{feff}!/xb\n")], says),
        (&[CODE, (IGNORE, "/a\n")], &[CODE], says),
        (&[CODE, (DEEP, "/a\n")], &[CODE], says),
        (&[(DEEP, "/a\n/b\n")], &[(DEEP, "/a\n")], says),
        // Git does not read this one.
        (&[("ignored", "/a\n")], &[("ignored", "!/b\n")], None),
    ]);
}

/// The worktree has one file for both then, so it would never match the merge.
#[test]
fn a_merge_that_adds_a_path_in_other_letters_is_left_out_if_the_disk_ignores_them() {
    const README: (&str, &str) = ("README.md", "x\n");
    const LOWER: (&str, &str) = ("readme.md", "y\n");
    const DEEP: (&str, &str) = ("Docs/a", "x\n");
    let ignores = Fixture::new().ignores_case(true);
    assert_left_out_in(
        &ignores,
        &[
            (
                &[README],
                &[README, ("a", ""), LOWER],
                Some("the merge adds \"readme.md\" beside a path"),
            ),
            (
                &[DEEP],
                &[DEEP, ("docs/b", "")],
                Some("the merge adds \"docs/b\" beside"),
            ),
            (
                &[DEEP],
                &[DEEP, ("docs", "")],
                Some("the merge adds \"docs\" beside"),
            ),
            (
                &[("\u{c9}", "")],
                &[("\u{c9}", ""), ("\u{e9}", "")],
                Some("the merge adds \"\u{e9}\" beside"),
            ),
            // The first one is deleted.
            (&[README], &[LOWER], None),
            // It is so already.
            (&[README, LOWER], &[README, LOWER, ("a", "")], None),
            (&[DEEP], &[DEEP, ("Docs/b", ""), README], None),
        ],
    );
    // With the same text, because the disk of this test can be one that ignores them.
    let (upper, lower) = (("README.md", "x\n"), ("readme.md", "x\n"));
    let tells_apart = Fixture::new().ignores_case(false);
    assert_left_out_in(&tells_apart, &[(&[upper], &[upper, lower], None)]);
    tells_apart
        .repo
        .git(&["config", "--unset", "core.ignoreCase"]);
    assert_left_out_in(&tells_apart, &[(&[upper], &[upper, lower], None)]);
}

/// Files that the merge does not touch can need a filter with it, or look changed.
#[test]
fn a_merge_that_changes_attributes_is_left_out() {
    const DEEP: &str = "deep/.gitattributes";
    const CODE: (&str, &str) = ("code", "x\n");
    let says = Some("the merge changes a .gitattributes");
    assert_left_out(&[
        (&[CODE], &[CODE, (ATTRIBUTES, "a text\n")], says),
        (&[CODE], &[CODE, (DEEP, "a text\n")], says),
        (&[CODE, (ATTRIBUTES, "a text\n")], &[CODE], says),
        (&[(ATTRIBUTES, "")], &[(ATTRIBUTES, "\n")], says),
        (&[CODE], &[CODE, ("gitattributes", "a text\n")], None),
    ]);
}

/// It can hang, or download what it writes.
#[test]
fn a_merge_that_changes_a_file_with_a_filter_is_left_out() {
    const TOP: (&str, &str) = (ATTRIBUTES, "*.bin filter=lfs\nplain.bin -filter\n");
    const DEEP: (&str, &str) = ("deep/.gitattributes", "some filter=other\n");
    assert_left_out(&[
        (
            &[TOP],
            &[TOP, ("a", "x\n"), ("b.bin", "x\n")],
            Some("the merge has \"b.bin\", which needs the filter \"lfs\""),
        ),
        (
            &[DEEP, ("deep/some", "x\n")],
            &[DEEP, ("deep/some", "y\n")],
            Some("the merge has \"deep/some\", which needs the filter \"other\""),
        ),
        (&[TOP], &[TOP, ("plain.bin", "x\n")], None),
        // These are not written.
        (
            &[TOP, ("b.bin", "")],
            &[TOP, ("b.bin", ""), ("a", "")],
            None,
        ),
        (&[TOP, ("b.bin", "")], &[TOP], None),
    ]);
}

/// Git shows it as changed as soon as it has written it, so no check could run on the merge, and
/// nobody could undo that.
#[test]
fn a_merge_with_a_file_that_does_not_fit_its_attributes_is_left_out() {
    const TEXT: (&str, &str) = (ATTRIBUTES, "*.txt text\n*.dos text eol=crlf\n");
    const WRONG: (&str, &str) = ("wrong.txt", "x\r\n");
    let says = Some("the merge has \"wrong.txt\", which does not fit its .gitattributes");
    assert_left_out(&[
        (&[TEXT], &[TEXT, WRONG], says),
        (
            &[TEXT, ("wrong.txt", "")],
            &[TEXT, ("a", "x\n"), WRONG],
            says,
        ),
        // It is so already.
        (&[TEXT, WRONG], &[TEXT, WRONG, ("a", "x\r\n")], None),
        (&[TEXT, WRONG], &[TEXT], None),
        (&[TEXT], &[TEXT, ("a.txt", "x\n"), ("b.dos", "x\n")], None),
    ]);
}

#[test]
fn what_nobody_can_read_about_a_filter_counts_as_one() {
    let entries = |all: &[&str]| all.iter().map(|&it| it.to_owned()).collect::<Vec<_>>();
    let none = entries(&["a", "filter", "unspecified", "b", "filter", "unset"]);
    assert_eq!(first_filter(&none), None);
    let second = entries(&["a", "filter", "unset", "b", "filter", "lfs"]);
    assert_eq!(first_filter(&second), Some(("b", "lfs")));
    let half = entries(&["a", "filter", "unset", "b"]);
    assert_eq!(first_filter(&half), Some(("?", "?")));
}

/// Otherwise Git fetches them one after the other.
#[test]
fn a_partial_clone_gets_all_files_that_differ_at_once() {
    let mut fixture = Fixture::new();
    let before = fixture.commit(&[("same", "same"), ("one", "x"), ("two", "x")]);
    let after = fixture.commit(&[("same", "same"), ("one", "1"), ("two", "2")]);
    fixture.repo.git(&["branch", "before", &before]);
    fixture.repo.git(&["branch", "after", &after]);
    fixture
        .repo
        .git(&["config", "uploadpack.allowFilter", "true"]);
    let clone = fixture.home.path().join("clone");
    let from = format!("file://{}", fixture.repo.path().display());
    let args = ["clone", "-q", "--no-checkout", "--filter=blob:none"];
    fixture
        .repo
        .git(&[&args[..], &[&from, clone.to_str().unwrap()]].concat());
    fixture.repo = TestRepo::at(clone);
    let missing = || {
        let list = ["rev-list", "--objects", "--missing=print", "--no-walk"];
        let list = fixture.repo.git(&[&list[..], &[&before, &after]].concat());
        list.lines().filter(|line| line.starts_with('?')).count()
    };
    assert_eq!(missing(), 4);

    get_files(fixture.repo.path(), &before, &after).unwrap();

    assert_eq!(missing(), 1, "that of the file that is the same");
}
