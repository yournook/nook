use std::time::Duration;

use tokio::time::timeout;

use super::{Holder, Line};
use crate::records::task::TaskId;

fn holder(project: &str, id: u64) -> Holder {
    (project.parse().unwrap(), TaskId::new(id).unwrap())
}

#[test]
fn the_turn_goes_to_the_one_that_came_first() {
    let line = Line::default();
    let first = line.join(holder("app", 1));
    // The same ID in another project is another task.
    let second = line.clone().join(holder("web", 1));
    let third = line.join(holder("app", 2));

    assert_eq!(first.waits_for(), None);
    assert_eq!(second.waits_for(), Some(holder("app", 1)));
    assert_eq!(third.waits_for(), Some(holder("app", 1)));

    drop(first);
    assert_eq!(second.waits_for(), None);
    assert_eq!(third.waits_for(), Some(holder("web", 1)));

    // It comes again, after the one that waits.
    let again = line.join(holder("app", 1));
    drop(second);
    assert_eq!(third.waits_for(), None);
    assert_eq!(again.waits_for(), Some(holder("app", 2)));
}

#[test]
fn one_that_stops_waiting_leaves_the_turn_where_it_is() {
    let line = Line::default();
    let first = line.join(holder("app", 1));
    let second = line.join(holder("app", 2));
    let third = line.join(holder("app", 3));

    drop(second);
    assert_eq!(first.waits_for(), None);
    assert_eq!(third.waits_for(), Some(holder("app", 1)));
    drop(first);
    assert_eq!(third.waits_for(), None);
}

/// The paused clock moves on only when nothing else can happen, so a timeout means
/// that the wait does not end.
#[tokio::test(start_paused = true)]
async fn a_wait_ends_when_the_turn_goes_on_and_not_when_the_line_changes_otherwise() {
    let line = Line::default();
    let has_turn = holder("app", 1);
    let first = line.join(has_turn.clone());
    let second = line.join(holder("app", 2));
    let mut wait = Box::pin(second.ended(&has_turn));
    let mut ends = async || timeout(Duration::from_secs(1), &mut wait).await.is_ok();

    assert!(!ends().await);
    drop(line.join(holder("app", 3)));
    assert!(!ends().await);
    drop(first);
    assert!(ends().await);
}
