use std::fs;
use std::os::unix::fs::symlink;

use super::super::fixture::{Fixture, SUBMODULES};
use super::*;

/// Git finds nothing in there, and a repository in it would not be known.
#[test]
fn a_repository_that_cannot_be_read_is_not_one_without_submodules() {
    let fixture = Fixture::new();
    let find = || fixture.git().with_submodules(vec!["sub".into()]);
    assert_eq!(find().unwrap(), SUBMODULES.map(PathBuf::from));

    let tree = fixture.in_dir("sub", &["rev-parse", "HEAD^{tree}"]);
    let (dir, file) = tree.split_at(2);
    let objects = fixture.git_dir_of("sub").join("objects");
    fs::remove_file(objects.join(dir).join(file)).unwrap();

    find().unwrap_err();
    let known = fixture.git().submodules_in("HEAD").unwrap();
    assert_eq!(known, [PathBuf::from("sub")]);
}

#[test]
fn a_repository_has_no_commit_only_if_that_is_certain() {
    let fixture = Fixture::new();
    let look = |path: &str| fixture.git().uncommitted_in_repository(Path::new(path));
    assert_eq!(look("sub").unwrap(), Some(Vec::new()));
    fixture
        .repo
        .git(&["init", "--quiet", "--initial-branch=main", "new"]);
    assert_eq!(look("new").unwrap(), None);

    let fails = || {
        let error = look("new").unwrap_err().to_string();
        let begin = "the repository new cannot be read: ";
        assert!(error.contains(begin), "{error}");
    };
    // A link to itself cannot be read, also by root.
    let git_dir = fixture.repo.path().join("new/.git");
    let branch = git_dir.join("refs/heads/main");
    symlink("main", &branch).unwrap();
    fails();
    fs::remove_file(&branch).unwrap();
    fs::write(&branch, "").unwrap();
    fails();
    fs::remove_file(&branch).unwrap();
    assert_eq!(look("new").unwrap(), None);
}

#[test]
fn all_files_have_to_be_committed_and_in_the_right_place() {
    let fixture = Fixture::new();
    let git = fixture.git();
    let are_committed = |repository: &str, files: &[&str]| {
        let files: Vec<_> = files.iter().map(PathBuf::from).collect();
        git.are_committed("HEAD", Path::new(repository), &files)
            .unwrap()
    };
    assert!(are_committed("", &["code", "sub"]));
    assert!(!are_committed("", &["code", "file"]));
    assert!(are_committed("sub", &["file", "inner"]));
    assert!(!are_committed("sub", &["code"]));
}
