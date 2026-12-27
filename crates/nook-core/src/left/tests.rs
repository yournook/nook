use nook_test_support::run_until_stopped;

use super::*;
use crate::spawn::spawn_leader;

#[tokio::test]
async fn a_process_that_still_runs_is_left() {
    let home = nook_test_support::TempHome::new();
    let mut command = tokio::process::Command::new("/bin/sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    command.kill_on_drop(true);
    let pipe = home.path().join("pipe");
    let (child, reader) = spawn_leader(command, None, &pipe).unwrap();

    let left = Trace::new(reader).unwrap().left().await.unwrap();

    let ids: Vec<u32> = left.iter().map(|process| process.pid).collect();
    assert!(ids.contains(&child.id().unwrap()), "{left:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_pipe_is_held_by_whoever_has_it_open() {
    let own = std::process::id();
    // No process has an ID as high as this.
    let gone = i32::MAX.unsigned_abs();
    let (reader, writer) = crate::spawn::pipe().unwrap();
    let mark = Trace::new(reader).unwrap().mark().unwrap();
    assert!(is_held(&[gone, own], &mark).unwrap());
    assert!(!is_held(&[gone], &mark).unwrap(), "not by that one");
    drop(writer);
    assert!(!is_held(&[own], &mark).unwrap());

    // The files of another user cannot be read, so nobody knows. In a container, the first
    // process can be one of this user.
    if std::fs::read_dir("/proc/1/fd").is_err() {
        is_held(&[1, own], &mark).unwrap_err();
    }
}

#[test]
fn the_start_is_read_from_the_file_of_linux_whatever_the_name_of_the_process() {
    let stat = "7 (a) b) S 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 8675309 1 2 3";
    assert_eq!(ticks_in(stat.as_bytes()), Some(8_675_309));
    assert_eq!(ticks_in(stat.replace(" S ", " Z ").as_bytes()), None);
    assert_eq!(ticks_in(b"7 (a) S 1"), None);
}
