use nook_test_support::run_until_stopped;

use super::*;
use crate::spawn::spawn_leader;

#[tokio::test]
async fn a_process_that_still_runs_is_left() {
    let mut command = tokio::process::Command::new("/bin/sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    command.kill_on_drop(true);
    let (child, reader) = spawn_leader(command, None).unwrap();

    let left = Trace::new(reader).unwrap().left().await.unwrap();

    let ids: Vec<u32> = left.iter().map(|process| process.pid).collect();
    assert!(ids.contains(&child.id().unwrap()), "{left:?}");
}

#[test]
fn the_start_is_read_from_the_file_of_linux_whatever_the_name_of_the_process() {
    let stat = "7 (a) b) S 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 8675309 1 2 3";
    assert_eq!(ticks_in(stat.as_bytes()), Some(8_675_309));
    assert_eq!(ticks_in(stat.replace(" S ", " Z ").as_bytes()), None);
    assert_eq!(ticks_in(b"7 (a) S 1"), None);
}
