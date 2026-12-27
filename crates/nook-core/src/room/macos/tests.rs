use std::path::Path;

use super::{is_critical, is_short};

#[test]
fn this_machine_says_whether_its_memory_is_short() {
    is_short(Path::new("/")).unwrap();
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
