use std::fs;
use std::process::Command;
use std::time::Duration;

use super::{Reading, each_line_up_to, open_file};
use crate::ReadLimit;
use crate::tokens::tests::{Dir, WIDE};

#[test]
fn only_a_line_over_the_limit_is_left_out() {
    let dir = Dir::new("long-line");
    let path = dir.write("file", "one\ntwo and more\nfour\nend");
    let mut lines = Vec::new();
    let file = open_file(&path).unwrap().unwrap();
    each_line_up_to(5, file, |line| {
        lines.push(String::from_utf8(line.to_vec()).unwrap());
    })
    .unwrap();
    assert_eq!(lines, ["one\n", "four\n", "end"]);
}

#[test]
fn what_is_gone_or_no_file_has_no_lines_and_keeps_nobody_waiting() {
    let dir = Dir::new("no-file");
    let pipe = dir.path().join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    fs::create_dir(dir.path().join("dir")).unwrap();
    for name in ["pipe", "dir", "gone", "pipe/below"] {
        let reading = Reading::within(WIDE);
        let read = reading.each_line(&dir.path().join(name), |line| panic!("{line:?}"));
        match name {
            "pipe/below" => assert!(read.is_err()),
            _ => assert!(read.is_ok() && !reading.has_all(), "{name}: {read:?}"),
        }
    }
    let first = Reading::within(WIDE).first_line::<u32>(&pipe);
    assert_eq!(first.unwrap(), None);
}

#[test]
fn all_files_of_a_run_share_one_limit() {
    let dir = Dir::new("limit");
    let paths = ["a", "b"].map(|name| dir.write(name, "1\n23\n"));
    let first = |limit| {
        let reading = Reading::within(limit);
        let first = reading.first_line::<u32>(&paths[0]).unwrap();
        (first, reading.has_all())
    };
    let lines = |limit| {
        let (reading, mut lines) = (Reading::within(limit), String::new());
        for path in &paths {
            let take = |line: &[u8]| lines += str::from_utf8(line).unwrap();
            reading.each_line(path, take).unwrap();
        }
        (lines, reading.has_all())
    };
    let bytes = |bytes| ReadLimit { bytes, ..WIDE };
    let no_time = ReadLimit {
        time: Duration::ZERO,
        ..WIDE
    };
    assert_eq!(lines(bytes(11)), ("1\n23\n1\n23\n".to_owned(), true));
    assert_eq!(lines(bytes(7)), ("1\n23\n1\n".to_owned(), false));
    assert_eq!(first(bytes(6)), (Some(1), true));
    for nothing in [bytes(0), no_time] {
        assert_eq!(lines(nothing), (String::new(), false));
        assert_eq!(first(nothing), (None, false));
    }
}
