use std::os::unix::fs::PermissionsExt;

use nook_test_support::TempHome;

use super::*;
use crate::system::error::describe;

/// Somebody who follows the log goes on after its beginning.
#[tokio::test]
async fn what_follows_in_a_log_has_room_and_the_settled_beginning_stays() {
    let home = TempHome::new();
    let logs = home.path();
    let line = "\n[nook: next]\n";
    let limit = usize::try_from(EARLIER_LIMIT).unwrap();
    let settled = usize::try_from(SETTLED).unwrap();
    // The earlier error output just fits.
    for (stream, size) in [("stdout", 64 * 1024 * 1024), ("stderr", limit)] {
        let earlier: Vec<u8> = b"0123456".iter().copied().cycle().take(size).collect();
        fs::write(logs.join(format!("setup.{stream}")), earlier).unwrap();
    }

    let (files, trimmer) = go_on(logs, "setup", "next").unwrap();
    for mut file in &files {
        file.write_all(b"of the next command\n").unwrap();
    }
    trimmer.finish().await;

    let read = |stream: &str| fs::read(logs.join(format!("setup.{stream}"))).unwrap();
    let after = format!("{line}of the next command\n");
    let (stdout, stderr) = (read("stdout"), read("stderr"));
    let begins = |bytes: &[u8]| {
        let mut expected = b"0123456".iter().cycle();
        bytes.iter().all(|byte| Some(byte) == expected.next())
    };
    assert!(begins(&stdout[..settled]));
    let end = String::from_utf8_lossy(&stdout[settled..]).into_owned();
    assert_eq!(end, format!("{EARLIER_CUT}{after}"));
    assert!(EARLIER_CUT.contains(" 48 MiB "));
    assert_eq!(stdout.len() - after.len(), 48 * 1024 * 1024);
    assert!(begins(&stderr[..limit]));
    assert_eq!(String::from_utf8_lossy(&stderr[limit..]), after);
}

/// Whoever reads the log of a step that has ended gets no more than the limit.
#[tokio::test]
async fn a_log_is_cut_off_once_its_trimmer_has_finished() {
    let home = TempHome::new();
    let (files, trimmer) = create(home.path(), "agent").unwrap();
    files[0].set_len(LIMIT + 1).unwrap();

    trimmer.finish().await;

    assert_eq!(files[0].metadata().unwrap().len(), LIMIT);
}

#[test]
fn only_the_id_of_a_step_has_logs_and_they_are_those_of_the_task() {
    let stdout = |id| with_id(Path::new("/logs"), id).map(|files| files.stdout);
    for (id, file) in [
        ("setup", "/logs/setup.stdout"),
        ("agent", "/logs/agent.stdout"),
        ("teardown", "/logs/teardown.stdout"),
        ("check-12", "/logs/check-12.stdout"),
        ("run-2/agent", "/logs/run-2/agent.stdout"),
        ("run-30/check-1", "/logs/run-30/check-1.stdout"),
        ("pass-2/check-1", "/logs/pass-2/check-1.stdout"),
        ("run-2/pass-3/check-1", "/logs/run-2/pass-3/check-1.stdout"),
    ] {
        assert_eq!(stdout(id).as_deref(), Some(Path::new(file)), "{id}");
    }
    for id in [
        "",
        "other",
        "../8/agent",
        "/etc/passwd",
        "run-2/../agent",
        "run-../agent",
        "run-2",
        "check-",
        "check-1/../../x",
        "check-01",
        "check-+1",
        "run-1/agent",
        "run-02/agent",
        "pass-2",
        "pass-1/check-1",
        "pass-02/check-1",
        "pass-../check-1",
        "pass-2/../check-1",
        "pass-2/run-2/check-1",
        "pass-2/setup",
        "pass-2/agent",
        "run-2/pass-2/teardown",
    ] {
        assert_eq!(stdout(id), None, "{id}");
    }
}

#[test]
fn the_first_run_keeps_the_log_directory_and_a_later_one_has_its_own() {
    let logs = Path::new("/n/logs/7");
    assert_eq!(run_dir(logs, 1), logs);
    assert_eq!(run_dir(logs, 2), Path::new("/n/logs/7/run-2"));
    assert_eq!(run_dir(logs, 10), Path::new("/n/logs/7/run-10"));
}

#[test]
fn the_logs_of_a_later_pass_are_where_its_step_ids_say() {
    let run = Path::new("/n/logs/7/run-2");
    for (pass, step) in [(1, "check-1"), (2, "pass-2/check-1"), (3, "pass-3/check-1")] {
        assert_eq!(pass_step(pass, "check-1"), step);
        assert_eq!(pass_dir(run, pass).join("check-1"), run.join(step));
    }
}

#[test]
fn step_ids_are_unique_across_runs() {
    let ids: Vec<String> = (1..=3)
        .flat_map(|run| [step_id(run, "agent"), step_id(run, &check_step(1))])
        .collect();
    assert_eq!(
        ids,
        [
            "agent",
            "check-1",
            "run-2/agent",
            "run-2/check-1",
            "run-3/agent",
            "run-3/check-1"
        ]
    );
}

#[test]
fn the_directory_of_a_check_is_private_and_has_nothing_of_an_earlier_start() {
    let home = TempHome::new();
    let dir = home.path().join("check-1.files");
    for _ in 0..2 {
        create_check_dir(&dir).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        fs::write(dir.join("left"), "").unwrap();
    }
}

#[test]
fn what_cannot_be_deleted_for_the_directory_of_a_check_is_an_error_that_says_why() {
    let home = TempHome::new();
    let path = home.path().join("check-1.files");
    fs::write(&path, "not a directory").unwrap();

    let error = describe(&create_check_dir(&path).unwrap_err());

    let expected = format!(
        "could not create the empty directory {} for a check: Not a directory",
        path.display()
    );
    assert!(error.starts_with(&expected), "{error}");
}

#[test]
fn logs_that_cannot_be_deleted_are_not_taken_for_none() {
    let home = TempHome::new();
    let logs = home.path().join("1");
    assert!(!delete(&logs).unwrap());
    fs::create_dir(&logs).unwrap();
    assert!(delete(&logs).unwrap());

    fs::write(&logs, "a file").unwrap();
    let error = delete(&logs.join("2")).unwrap_err().to_string();
    let says = format!("could not delete the task logs {}", logs.display());
    assert!(error.starts_with(&says), "{error}");
}
