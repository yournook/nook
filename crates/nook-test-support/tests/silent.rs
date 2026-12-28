use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_test_support::{SilentFile, TempHome, starting, wait_until};

#[test]
fn a_silent_file_keeps_its_readers_waiting_until_it_is_dropped() {
    let home = TempHome::new();
    let silent = SilentFile::new(home.path().join("file"));
    let path = silent.path().to_owned();
    // It stays the silent one, as for somebody who found that just before the drop.
    let found = home.path().join("found");
    fs::hard_link(&path, &found).unwrap();
    let read = |path: &Path| {
        let _starting = starting();
        let mut cat = Command::new("cat");
        cat.arg(path).stdin(Stdio::null());
        cat.stdout(Stdio::null()).stderr(Stdio::null());
        cat.spawn().unwrap()
    };
    let mut readers: Vec<_> = (0..20).map(|_| read(&path)).collect();
    assert!(readers[0].try_wait().unwrap().is_none());

    drop(silent);

    // One that opens it only now finds it empty.
    readers.push(read(&path));
    readers.push(read(&found));
    for mut reader in readers {
        let ended = wait_until(Duration::from_secs(60), || {
            reader.try_wait().unwrap().ok_or("it still reads")
        });
        assert!(ended.success());
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "");
}
