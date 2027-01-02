use nook_protocol::event::{BuiltOn, CommitsFound, Event};

use super::CommitRecorded;
use super::samples::sample_diff;
use crate::records::store::fixture::{Fixture, created};
use crate::run::by_hand::samples::sample_by_hand;
use crate::run::earlier::event::samples::sample_base_conflict;

#[test]
fn what_a_run_came_to_is_recorded_as_a_whole_or_not_at_all() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let commit = CommitRecorded {
        commit: "c0ffee".to_owned(),
        created: true,
        skips_ci: false,
    };
    let taken = BuiltOn {
        start: "ba5e".to_owned(),
        of: Vec::new(),
        from_github: None,
    };
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                       WHEN NEW.kind = 'diff_summary_recorded'
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    store.conn().execute_batch(refuses).unwrap();
    let found = CommitsFound {
        by_hand: None,
        kept: sample_by_hand().commits,
        without_base: false,
    };
    let result = || (&commit, Some(found.clone()));
    let unsolved = sample_base_conflict();
    let changes = || Some((taken.clone(), Some(unsolved.clone())));
    let recorded = store.record_result(id, changes(), result(), &sample_diff());
    recorded.unwrap_err();
    assert_eq!(store.events(id).unwrap().len(), 1);

    let accepts = store.conn().execute_batch("DROP TRIGGER refusal");
    accepts.unwrap();
    let recorded = store.record_result(id, changes(), result(), &sample_diff());
    recorded.unwrap();
    assert_eq!(store.task(id).unwrap().base_conflict(), Some(&unsolved));
    let events = store.events(id).unwrap().into_iter().skip(1);
    let events: Vec<_> = events.map(|recorded| recorded.event).collect();
    let expected = [
        Event::ChangesTaken(taken),
        Event::UpdateConflicted(Box::new(unsolved)),
        Event::CommitRecorded(commit),
        Event::CommitsFound(found),
        Event::DiffSummaryRecorded(sample_diff()),
    ];
    assert_eq!(events, expected);
}
