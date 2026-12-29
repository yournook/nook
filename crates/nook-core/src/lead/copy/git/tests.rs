use nook_test_support::{SilentFile, TempHome, TestRepo};

use super::*;

/// Git reads the settings first, and waits for them here as on a disk that is gone.
#[test]
fn a_repository_that_does_not_answer_holds_nobody_up() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let config = repo.path().join(".git/config");
    fs::remove_file(&config).unwrap();
    let silent = SilentFile::new(config);
    let error = Source::in_time(repo.path(), Duration::from_millis(100)).unwrap_err();
    assert_eq!(error.to_string(), NO_ANSWER);
    drop(silent);
    let source = Source::in_time(repo.path(), Duration::from_mins(1)).unwrap();
    assert_eq!(source.format, "sha1");
}

#[test]
fn a_path_is_written_as_git_reads_it() {
    let path = Path::new("/a line\nbreak/\"quotes\"/back\\slash");
    let expected = br#""/a line\nbreak/\"quotes\"/back\\slash""#;
    assert_eq!(quoted(path), expected);
}
