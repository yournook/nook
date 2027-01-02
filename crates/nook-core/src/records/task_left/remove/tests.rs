use nook_test_support::TempHome;

use super::*;
use crate::system::logging::logged;

/// Nook also keeps the files if it could not find that out.
#[test]
fn the_log_does_not_claim_that_a_process_goes_on() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let (project, id) = ("app".parse().unwrap(), TaskId::new(1).unwrap());
    let directory = task_dir::create(&nook, &project, id).unwrap();

    let remove = || remove_temporary(&nook, &project, id, NeededBy::Process);
    let ((), log) = logged(remove);

    assert!(directory.exists());
    let why = "a process that was started for them may go on and need them";
    assert!(log.contains(why), "{log}");
}

#[test]
fn the_log_says_what_was_removed_only_if_something_was() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let (project, id) = ("app".parse().unwrap(), TaskId::new(1).unwrap());
    let directory = task_dir::create(&nook, &project, id).unwrap();
    let remove = || remove_temporary(&nook, &project, id, NeededBy::Nothing);

    let ((), log) = logged(remove);
    assert!(!directory.exists());
    assert!(log.contains("removed the temporary files"), "{log}");

    let ((), log) = logged(remove);
    assert_eq!(log, "", "there was nothing");
}
