use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use nook_test_support::TempHome;

use super::{Line, LoggedOperation, LoggedOperations, OperationLog, TAIL, count, path};
use crate::run::operation::{Answer, Operation, OperationEnd};

fn read(path: &Path) -> io::Result<LoggedOperations> {
    super::read(File::open(path)?)
}

fn operation(call: &str) -> LoggedOperation {
    LoggedOperation {
        run: 2,
        number: 1,
        at: UNIX_EPOCH + Duration::from_millis(7),
        call: Some(call.to_owned()),
        operation: Operation::Command {
            command: "ls".to_owned(),
        },
        answer: Answer::Allow,
        end: None,
    }
}

fn ended(call: &str) -> Line {
    Line::Ended {
        run: 2,
        at: UNIX_EPOCH + Duration::from_millis(9),
        call: call.to_owned(),
        end: OperationEnd::Failed,
    }
}

#[test]
fn the_count_is_the_number_of_the_last_operation_wherever_that_is() {
    let home = TempHome::new();
    let logs = home.path().join("logs");
    let counted = || count(&path(&logs)).unwrap();
    let mut log = OperationLog::create(&logs).unwrap();
    assert_eq!(counted(), (0, false));
    log.add(&ended("unknown")).unwrap();
    assert_eq!(counted(), (0, false));

    for expected in 1..=3 {
        let numbered = LoggedOperation {
            number: log.next_number(),
            ..operation("a")
        };
        log.add(&Line::Operation(numbered)).unwrap();
        assert_eq!(counted(), (expected, false));
    }
    for _ in 0..TAIL / 32 {
        log.add(&ended("a")).unwrap();
    }
    assert_eq!(counted(), (3, false));
    log.limit = 0;
    log.add(&ended("a")).unwrap();
    assert_eq!(counted(), (3, true));

    let mut log = OperationLog::create(&logs).unwrap();
    let edit_of_many = LoggedOperation {
        number: 4,
        operation: Operation::Edit {
            paths: vec!["p".repeat(4096); 40],
        },
        ..operation("b")
    };
    log.add(&Line::Operation(edit_of_many)).unwrap();
    assert_eq!(counted(), (4, false));
}

#[test]
fn a_file_never_gets_larger_than_its_limit_and_its_end_says_what_is_missing() {
    let home = TempHome::new();
    let logs = home.path().join("logs");
    let file = path(&logs);
    let size = || fs::metadata(&file).unwrap().len();
    let mut log = OperationLog::create(&logs).unwrap();
    log.add(&Line::Operation(operation("a"))).unwrap();
    log.limit = 2 * size();
    // There is room for one more, but not for the line about what is missing.
    log.add(&Line::Operation(operation("b"))).unwrap();
    log.add(&ended("a")).unwrap();

    assert!(size() <= log.limit);
    let logged = read(&file).unwrap();
    assert_eq!(logged.operations, [operation("a")]);
    assert!(logged.is_cut);
    let text = fs::read_to_string(&file).unwrap();
    let end = r#"{"type":"cut","message":"operations over the limit of 64 MiB were left out"}"#;
    assert_eq!(text.lines().last(), Some(end));
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn an_end_belongs_to_the_operation_with_its_call_and_a_broken_line_to_none() {
    let home = TempHome::new();
    let logs = home.path().join("logs");
    let mut log = OperationLog::create(&logs).unwrap();
    for line in [
        Line::Operation(operation("a")),
        Line::Operation(operation("b")),
        ended("a"),
        ended("unknown"),
    ] {
        log.add(&line).unwrap();
    }
    let mut text = fs::read_to_string(path(&logs)).unwrap();
    text.push_str("{\"type\":\"operation\",\"ru");
    fs::write(path(&logs), text).unwrap();

    let logged = read(&path(&logs)).unwrap();

    let failed = LoggedOperation {
        end: Some(OperationEnd::Failed),
        ..operation("a")
    };
    assert_eq!(logged.operations, [failed, operation("b")]);
    assert!(!logged.is_cut);
}

#[test]
fn what_fits_exactly_is_kept() {
    let home = TempHome::new();
    let logs = home.path().join("logs");
    let cut = super::text(&Line::Cut {
        message: super::CUT.to_owned(),
    });
    let line = Line::Operation(operation("a"));
    let length = super::text(&line).unwrap().len() + cut.unwrap().len();
    for missing in [0, 1] {
        let mut log = OperationLog::create(&logs).unwrap();
        log.limit = (length - missing) as u64;
        log.add(&line).unwrap();
        assert_eq!(read(&path(&logs)).unwrap().is_cut, missing == 1);
    }
}
