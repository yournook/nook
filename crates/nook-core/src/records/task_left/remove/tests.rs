use nook_test_support::TempHome;

use super::*;
use crate::system::logging::logged;

/// Nook also keeps them if it failed to find out whether a process goes on.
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
