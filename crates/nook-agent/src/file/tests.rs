use std::fs;
use std::process::Command;

use super::{each_line, each_line_up_to, first_line, open_file};
use crate::tokens::tests::Dir;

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
        let read = each_line(&dir.path().join(name), |line| panic!("{line:?}"));
        assert!(read.is_ok() || name == "pipe/below", "{name}: {read:?}");
    }
    assert_eq!(first_line::<u32>(&pipe).unwrap(), None);
}
