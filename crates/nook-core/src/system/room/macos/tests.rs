use std::fs;

use nook_test_support::{TempHome, write_executable};

use super::{is_critical, is_short};

#[test]
fn the_system_says_whether_memory_is_short() {
    let home = TempHome::new();
    let program = home.path().join("usr/sbin/sysctl");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    for (level, short) in [(1, false), (4, true)] {
        write_executable(&program, &format!("#!/bin/sh\necho {level}\n"));
        assert_eq!(is_short(home.path()).unwrap(), short, "{level}");
    }
}

#[test]
fn a_warning_is_not_yet_short() {
    for (level, short) in [("1\n", false), ("2\n", false), ("4\n", true)] {
        assert_eq!(is_critical(level).unwrap(), short, "{level}");
    }
    assert_eq!(
        is_critical("").unwrap_err().to_string(),
        "sysctl said \"\" about the memory"
    );
}
