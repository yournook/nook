use nook_protocol::event::{Event, ProcessGroupStarted, ProcessesLeft};

use super::last_group;
use crate::records::store::fixture::change;
use crate::records::task::TaskState::{Error as Errored, Passed, Preparing, Queued};
use crate::run::recovery::event::Leader;

#[test]
fn the_last_group_is_that_of_a_teardown_only_if_no_run_ended_after_it() {
    let group = |pgid| {
        let leader = Leader {
            pgid,
            started: None,
            mark: None,
        };
        let started = ProcessGroupStarted::new(leader, "now".to_owned());
        Event::ProcessGroupStarted(started)
    };
    let goes = |from, to| Event::StateChanged(change(from, to, "test"));
    let ends = || goes(Preparing, Errored);
    let left = || {
        Event::ProcessesLeft(ProcessesLeft {
            step: "teardown".to_owned(),
            processes: Vec::new(),
        })
    };
    for (events, expected) in [
        (vec![], None),
        (vec![group(7), ends()], None),
        (vec![group(7), ends(), group(8)], Some(8)),
        (vec![ends(), group(8), group(9)], Some(9)),
        // The state of a task that is over can change while its teardown runs.
        (vec![ends(), group(8), goes(Errored, Passed)], Some(8)),
        (vec![ends(), group(8), goes(Errored, Queued)], Some(8)),
        // What it left was told.
        (vec![ends(), group(8), left()], None),
        (vec![left(), group(8)], Some(8)),
    ] {
        let shown = format!("{events:?}");
        let last = last_group(events.into_iter());
        assert_eq!(last.map(|group| group.pgid), expected, "{shown}");
    }
}
