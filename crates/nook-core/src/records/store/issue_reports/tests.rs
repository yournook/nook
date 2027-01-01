use crate::records::issue::report::IssueReport;
use crate::records::store::fixture::{Fixture, created};

#[test]
fn what_was_written_last_for_each_task_is_kept_and_is_no_event() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let [one, other] =
        ["nook/1", "nook/2"].map(|branch| store.create_task(|_| created(branch)).unwrap().id);
    assert_eq!(store.issue_report(one).unwrap(), None);
    let last = store.last_seq().unwrap();
    let (old, of_other) = (IssueReport::new(one), IssueReport::new(other));
    let mut new = old.clone();
    new.problem = Some("No".to_owned());

    store.save_issue_report(one, &old).unwrap();
    store.save_issue_report(one, &new).unwrap();
    store.save_issue_report(other, &of_other).unwrap();

    assert_eq!(store.last_seq().unwrap(), last);
    let store = fixture.open();
    assert_eq!(store.issue_report(one).unwrap(), Some(new.clone()));
    let all = [(one, new), (other, of_other)].into();
    assert_eq!(store.issue_reports().unwrap(), all);
}
