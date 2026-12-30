use std::os::unix::fs::symlink;

use nook_protocol::event::{DiffSummary, FileChange};
use nook_test_support::{TempHome, TestRepo};

use super::{TestFile, TestFiles, Tests, read};
use crate::repository::task_git::TaskGit;

const GO: &str = "package a\nfunc TestA(t *testing.T) {}\n";

/// What [`read`] finds between two commits, the first with what `before` does to the
/// repository and the second also with what `after` does. `changed` are the paths that
/// the summary of the changes names.
fn read_between(
    before: impl FnOnce(&TestRepo),
    after: impl FnOnce(&TestRepo),
    changed: &[&str],
) -> TestFiles {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    before(&repo);
    let base_commit = repo.commit("before");
    after(&repo);
    let commit = repo.commit("after");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let change = |path: &&str| FileChange {
        path: (*path).to_owned(),
        is_new: false,
        added: Some(1),
        deleted: Some(1),
    };
    let files = changed.iter().map(change).collect();
    read(&git, &DiffSummary { base_commit, files }, &commit).unwrap()
}

/// One line for each file: its path, and its tests or why there are none, before and
/// after.
fn lines(files: &[TestFile]) -> Vec<String> {
    let names = |tests: &Result<Tests, String>| match tests {
        Ok(tests) => {
            let names = tests.all.iter().map(|test| &*test.name);
            format!("{:?}", names.collect::<Vec<_>>())
        }
        Err(why) => why.clone(),
    };
    let line = |file: &TestFile| {
        let (before, after) = (names(&file.before), names(&file.after));
        format!("{}: {before}, then {after}", file.path)
    };
    files.iter().map(line).collect()
}

#[test]
fn both_versions_of_every_file_with_tests_are_read_in_its_language() {
    let found = read_between(
        |repo| {
            repo.write("a.rs", "#[test] fn a() {}");
            repo.write("changed_test.go", GO);
            repo.write("deleted_test.go", GO);
            repo.write("linked_test.go", GO);
            repo.write("notes.txt", "a");
            repo.write("same_test.go", GO);
        },
        |repo| {
            repo.write("a.rs", "#[test] fn b() {}");
            repo.write("added_test.go", GO);
            repo.write("binary_test.go", b"package a // \xff");
            repo.write("changed_test.go", GO.replace("TestA", "TestB"));
            repo.delete("deleted_test.go").delete("linked_test.go");
            symlink("same_test.go", repo.path().join("linked_test.go")).unwrap();
            repo.write("notes.txt", "b");
        },
        &["notes.txt", "a.rs"],
    );

    assert_eq!(lines(&found.rust), [r#"a.rs: ["a"], then ["b"]"#]);
    assert_eq!(
        lines(&found.other),
        [
            r#"added_test.go: [], then ["TestA"]"#,
            "binary_test.go: [], then it is not UTF-8",
            r#"changed_test.go: ["TestA"], then ["TestB"]"#,
            r#"deleted_test.go: ["TestA"], then []"#,
            r#"linked_test.go: ["TestA"], then []"#,
        ]
    );
}

#[test]
fn a_file_is_read_if_it_has_at_most_4_mib() {
    let of_size = |size: usize| format!("{GO}//{}", "x".repeat(size - GO.len() - 2));
    let limit = 4_194_304;

    let found = read_between(
        |repo| _ = repo.write("a_test.go", of_size(limit)),
        |repo| _ = repo.write("a_test.go", of_size(limit + 1)),
        &["a_test.go"],
    );

    let expected = r#"a_test.go: ["TestA"], then it is larger than 4 MiB"#;
    assert_eq!(lines(&found.other), [expected]);
}
