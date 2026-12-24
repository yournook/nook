//! The tests in the files that a task changed, in every language that Nook compares.
//!
//! Both versions of a file are read from Git, and nothing is run. The tests of Rust are
//! found by [`rust_tests`], and those of the other languages by [`nook_test_reader`].

use nook_test_reader::{Language, TestFile, Tests, language_of};

use crate::Error;
use crate::event::DiffSummary;
use crate::rust_tests::{self, RustFile};
use crate::task_git::TaskGit;

/// The largest file that is read, in bytes.
const MAX_SIZE: usize = 4 << 20;

/// The changed files that can hold tests.
#[derive(Debug)]
pub(crate) struct TestFiles {
    /// Those in Rust.
    pub(crate) rust: Vec<RustFile>,
    /// Those in every other language.
    pub(crate) other: Vec<TestFile>,
}

/// What finds the tests in a file.
#[derive(Clone, Copy)]
enum Reader {
    Rust,
    Other(&'static Language),
}

impl Reader {
    /// The one for the file `path`, or `None` if it holds no tests that Nook compares.
    fn of(path: &str) -> Option<Self> {
        if rust_tests::is_rust(path) {
            return Some(Self::Rust);
        }
        language_of(path).map(Self::Other)
    }

    fn tests_in(self, source: &str) -> Result<Tests, String> {
        match self {
            Self::Rust => rust_tests::tests_in(source).map(Tests::from),
            Self::Other(language) => language.tests_in(source),
        }
    }
}

/// Reads the tests of every file with tests in `changes`, as they are in the base commit
/// and in `commit`.
///
/// # Errors
///
/// Fails if git cannot list the changed files. A file that cannot be read is not an error
/// here: its [`TestFile`] says so.
pub(crate) fn read(git: &TaskGit, changes: &DiffSummary, commit: &str) -> Result<TestFiles, Error> {
    let mut files = TestFiles {
        rust: Vec::new(),
        other: Vec::new(),
    };
    if !{ changes.files.iter() }.any(|file| Reader::of(&file.path).is_some()) {
        return Ok(files);
    }
    let output = git.git([
        "diff-tree",
        "-r",
        "-z",
        "--raw",
        "--no-abbrev",
        "--no-renames",
        &changes.base_commit,
        commit,
    ]);
    let output = output.text()?;
    let mut fields = output.split_terminator('\0');
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        let Some(reader) = Reader::of(path) else {
            continue;
        };
        let entry: Vec<&str> = entry.trim_start_matches(':').split(' ').collect();
        let &[old_mode, new_mode, old_id, new_id, _] = entry.as_slice() else {
            return Err(Error::git("diff-tree", "unexpected output"));
        };
        let file = TestFile {
            path: path.to_owned(),
            before: tests_of(git, reader, old_mode, old_id),
            after: tests_of(git, reader, new_mode, new_id),
        };
        match reader {
            Reader::Rust => files.rust.push(file),
            Reader::Other(_) => files.other.push(file),
        }
    }
    Ok(files)
}

fn tests_of(git: &TaskGit, reader: Reader, mode: &str, id: &str) -> Result<Tests, String> {
    // Anything else is no file, a link, or another repository.
    if !mode.starts_with("100") {
        return Ok(Tests::default());
    }
    let content = git
        .blob(id, MAX_SIZE + 1)
        .map_err(|error| format!("it could not be read: {error}"))?;
    if content.len() > MAX_SIZE {
        return Err(format!("it is larger than {} MiB", MAX_SIZE >> 20));
    }
    let source = str::from_utf8(&content).map_err(|_| "it is not UTF-8".to_owned())?;
    reader.tests_in(source)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use nook_test_support::{TempHome, TestRepo};

    use super::{TestFile, TestFiles, Tests, read};
    use crate::event::{DiffSummary, FileChange};
    use crate::task_git::TaskGit;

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
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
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
}
