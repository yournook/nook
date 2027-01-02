use nook_test_support::run_until_stopped;

use super::*;
use crate::system::spawn::spawn_leader;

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
    let gone = i32::MAX.unsigned_abs();
    let (reader, writer) = crate::system::spawn::pipe().unwrap();
    let mark = Trace::new(reader).unwrap().mark().unwrap();
    assert!(is_held(&[gone, own], &mark).unwrap());
    assert!(!is_held(&[gone], &mark).unwrap(), "not by that one");
    drop(writer);
    assert!(!is_held(&[own], &mark).unwrap());

    // The files of another user can never be read.
    assert!(!is_held(&[1, own], &mark).unwrap());
}

#[cfg(target_os = "linux")]
#[test]
fn a_process_whose_files_cannot_be_read_is_not_one_without_the_pipe() {
    let first = std::fs::read_dir("/proc/1/fd");
    // The superuser can read them.
    if let Err(refused) = first {
        let error = has_mark(1, "pipe:[1]").unwrap_err();
        assert_eq!(error.kind(), refused.kind());
    }
    assert!(!has_mark(i32::MAX, "pipe:[1]").unwrap());
}

#[test]
fn a_file_that_nobody_could_look_for_is_not_known_unless_the_system_refuses_it_for_good() {
    let has = |id| match id {
        1 => Ok(true),
        2 => Ok(false),
        3 => Err(io::Error::other("too many open files")),
        _ => Err(io::ErrorKind::PermissionDenied.into()),
    };
    for (ids, expected) in [
        (&[][..], Some(false)),
        (&[2], Some(false)),
        (&[2, 1], Some(true)),
        (&[3, 1], Some(true)),
        (&[3, 2], None),
        (&[4, 2], Some(false)),
        (&[4, 1], Some(true)),
        // The refused process does not hide that nobody knows about the other one.
        (&[3, 4], None),
        (&[4, 3], None),
    ] {
        assert_eq!(any_has(ids, has).ok(), expected, "{ids:?}");
    }
}

#[test]
fn the_start_is_read_from_the_file_of_linux_whatever_the_name_of_the_process() {
    let stat = "7 (a) b) S 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 8675309 1 2 3";
    assert_eq!(ticks_in(stat.as_bytes()), Some(8_675_309));
    assert_eq!(ticks_in(stat.replace(" S ", " Z ").as_bytes()), None);
    assert_eq!(ticks_in(b"7 (a) S 1"), None);
}
