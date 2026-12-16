mod common;

use nook_test_support::{TempHome, assert_golden};

const ACTUAL: &str = "same line\nnew line\n";

#[test]
fn a_matching_golden_file_passes() {
    let home = TempHome::new();
    let path = home.path().join("golden/out.txt");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "same line\nold line\n").unwrap();

    let output = common::run_test_in_child("golden_inner", |command| {
        command
            .env("NOOK_TEST_GOLDEN_PATH", &path)
            .env("NOOK_TEST_GOLDEN_ACTUAL", "same line\nold line\n");
    });

    common::assert_child_passed(&output);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "same line\nold line\n"
    );
}

#[test]
fn a_golden_mismatch_fails_with_a_diff() {
    let home = TempHome::new();
    let path = home.path().join("out.txt");
    std::fs::write(&path, "same line\nold line\n").unwrap();

    let output = common::run_test_in_child("golden_inner", |command| {
        command
            .env("NOOK_TEST_GOLDEN_PATH", &path)
            .env("NOOK_TEST_GOLDEN_ACTUAL", ACTUAL);
    });

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("-old line"), "{stderr}");
    assert!(stderr.contains("+new line"), "{stderr}");
    assert!(stderr.contains(" same line"), "{stderr}");
    assert!(stderr.contains("--- expected"), "{stderr}");
    assert!(stderr.contains("+++ actual"), "{stderr}");
    assert!(stderr.contains("UPDATE_GOLDEN=1"), "{stderr}");
    assert!(stderr.contains("out.txt"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "same line\nold line\n"
    );
}

#[test]
fn a_missing_golden_file_fails_with_a_diff_and_is_not_created() {
    let home = TempHome::new();
    let path = home.path().join("missing.txt");

    let output = common::run_test_in_child("golden_inner", |command| {
        command
            .env("NOOK_TEST_GOLDEN_PATH", &path)
            .env("NOOK_TEST_GOLDEN_ACTUAL", ACTUAL);
    });

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("does not exist"), "{stderr}");
    assert!(stderr.contains("+new line"), "{stderr}");
    assert!(stderr.contains("UPDATE_GOLDEN=1"), "{stderr}");
    assert!(!path.exists());
}

#[test]
fn update_golden_rewrites_the_file() {
    let home = TempHome::new();
    let path = home.path().join("out.txt");
    std::fs::write(&path, "same line\nold line\n").unwrap();

    let output = common::run_test_in_child("golden_inner", |command| {
        command
            .env("UPDATE_GOLDEN", "1")
            .env("NOOK_TEST_GOLDEN_PATH", &path)
            .env("NOOK_TEST_GOLDEN_ACTUAL", ACTUAL);
    });

    common::assert_child_passed(&output);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), ACTUAL);
}

#[test]
fn update_golden_creates_the_file_and_its_directories() {
    let home = TempHome::new();
    let path = home.path().join("a/b/out.txt");

    let output = common::run_test_in_child("golden_inner", |command| {
        command
            .env("UPDATE_GOLDEN", "1")
            .env("NOOK_TEST_GOLDEN_PATH", &path)
            .env("NOOK_TEST_GOLDEN_ACTUAL", ACTUAL);
    });

    common::assert_child_passed(&output);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), ACTUAL);
}

#[test]
fn only_update_golden_set_to_1_rewrites_files() {
    let home = TempHome::new();
    let path = home.path().join("out.txt");
    std::fs::write(&path, "same line\nold line\n").unwrap();

    let output = common::run_test_in_child("golden_inner", |command| {
        command
            .env("UPDATE_GOLDEN", "0")
            .env("NOOK_TEST_GOLDEN_PATH", &path)
            .env("NOOK_TEST_GOLDEN_ACTUAL", ACTUAL);
    });

    assert!(!output.status.success());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "same line\nold line\n"
    );
}

/// Runs only in a child of the tests above, which tell it what to check.
#[test]
fn golden_inner() {
    let Some(path) = std::env::var_os("NOOK_TEST_GOLDEN_PATH") else {
        return;
    };
    let actual = std::env::var("NOOK_TEST_GOLDEN_ACTUAL").unwrap();
    assert_golden(path, &actual);
}
