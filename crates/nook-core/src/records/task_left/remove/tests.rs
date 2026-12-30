use nook_test_support::TempHome;

use super::*;
use crate::system::logging::logged;

#[test]
fn the_log_says_what_was_removed_and_nothing_if_nothing_was_there() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let project = "app".parse().unwrap();
    let nothing = NeededBy::Nothing;
    let remove = || logged(|| remove_temporary(&nook, &project, Whose::Trial, nothing)).1;
    assert_eq!(remove(), "");

    task_dir::create(&nook, &project, Whose::Trial).unwrap();
    let log = remove();
    assert!(log.contains("removed the temporary files"), "{log}");
}

/// Nook also keeps them if it failed to find out whether a process goes on.
#[test]
fn the_log_does_not_claim_that_a_process_goes_on() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let project = "app".parse().unwrap();
    let directory = task_dir::create(&nook, &project, Whose::Trial).unwrap();

    let remove = || remove_temporary(&nook, &project, Whose::Trial, NeededBy::Process);
    let ((), log) = logged(remove);

    assert!(directory.exists());
    let why = "a process that was started for them may go on and need them";
    assert!(log.contains(why), "{log}");
}
