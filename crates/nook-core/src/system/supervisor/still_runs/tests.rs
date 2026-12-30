use std::collections::{HashSet, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};

use tokio::time::Instant;

use super::{LIST_INTERVAL, StillRuns, groups_and_sessions};

/// A list that returns `each` of these, one after the other, and how many are left.
fn lists(
    each: impl IntoIterator<Item = io::Result<Vec<i32>>>,
) -> (
    impl Fn() -> io::Result<HashSet<i32>> + Clone + Send + 'static,
    impl Fn() -> usize,
) {
    let left = Arc::new(Mutex::new(VecDeque::from_iter(each)));
    let next = Arc::clone(&left);
    let list = move || {
        let next = next.lock().unwrap().pop_front();
        next.expect("nobody lists more often")
            .map(HashSet::from_iter)
    };
    (list, move || left.lock().unwrap().len())
}

/// The time only passes while the waits sleep.
#[tokio::test(start_paused = true)]
async fn whoever_waits_for_a_shutdown_shares_each_list_of_the_processes() {
    let runs = StillRuns::default();
    let (list, left) = lists([
        Err(io::Error::other("no list")),
        Ok(vec![7, 8]),
        Ok(vec![8, 10]),
        // The process 9 was started while the last list was made, and by one that ended then.
        Ok(vec![9, 10]),
        Ok(vec![10]),
        Ok(vec![10]),
    ]);
    let start = Instant::now();
    let waited = async |ids: &[i32]| {
        runs.until_none_of(ids, list.clone()).await;
        start.elapsed()
    };

    // One for each task, and one of them has two groups.
    let (first, second, third) = tokio::join!(waited(&[7]), waited(&[8, 9]), waited(&[11]));

    // A list that fails says nothing about any of them, and it takes two in a row without one.
    assert_eq!(third, 2 * LIST_INTERVAL);
    assert_eq!(first, 3 * LIST_INTERVAL);
    assert_eq!(second, 5 * LIST_INTERVAL);
    assert_eq!(left(), 0);
}

/// What one list says is forgotten if the next one fails or has the group again.
#[tokio::test(start_paused = true)]
async fn only_two_lists_in_a_row_show_that_a_group_has_ended() {
    for between in [Ok(vec![7]), Err(io::Error::other("no list"))] {
        let (list, left) = lists([Ok(vec![]), between, Ok(vec![]), Ok(vec![])]);
        StillRuns::default().until_none_of(&[7], list).await;
        assert_eq!(left(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn nothing_is_listed_for_a_task_without_a_process() {
    let (list, _) = lists([]);
    StillRuns::default().until_none_of(&[], list).await;
}

#[test]
fn a_process_that_runs_is_found_by_its_group_and_by_its_session() {
    let own = [nix::unistd::getpgrp(), nix::unistd::getsid(None).unwrap()];
    let running = groups_and_sessions().unwrap();
    for id in own.map(nix::unistd::Pid::as_raw) {
        assert!(running.contains(&id), "{id}: {running:?}");
    }
}
