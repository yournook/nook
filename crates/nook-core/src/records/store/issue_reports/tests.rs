use crate::records::issue::report::{IssuePlace, IssueReport};
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskId;

fn report(id: TaskId, number: u64) -> IssueReport {
    let repository = "yournook/app".to_owned();
    IssueReport::new(id, IssuePlace { repository, number })
}

#[test]
fn what_was_written_last_for_each_task_is_kept_and_is_no_event() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let [one, other] =
        ["nook/1", "nook/2"].map(|branch| store.create_task(|_| created(branch)).unwrap().id);
    assert_eq!(store.issue_report(one, 7).unwrap(), None);
    let last = store.last_seq().unwrap();
    let (old, of_other) = (report(one, 7), report(other, 7));
    let mut new = old.clone();
    new.problem = Some("No".to_owned());

    store.save_issue_report(one, &old).unwrap();
    store.save_issue_report(one, &new).unwrap();
    store.save_issue_report(other, &of_other).unwrap();

    assert_eq!(store.last_seq().unwrap(), last);
    let store = fixture.open();
    assert_eq!(store.issue_report(one, 7).unwrap(), Some(new.clone()));
    let all = [(one, vec![new]), (other, vec![of_other])].into();
    assert_eq!(store.issue_reports().unwrap(), all);
}

#[test]
fn what_was_written_to_each_issue_of_a_task_is_kept_on_its_own() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let [first, mut second, mut third] = [7, 8, 9].map(|number| report(id, number));
    for report in [&first, &second, &third] {
        store.save_issue_report(id, report).unwrap();
    }
    for (changed, problem) in [(&mut second, "No"), (&mut third, "Not either")] {
        changed.problem = Some(problem.to_owned());
        store.save_issue_report(id, changed).unwrap();
    }

    let store = fixture.open();
    let mut all = store.issue_reports_of(id).unwrap();
    assert_eq!(all[0], third);
    all.sort_by_key(|report| report.issue.as_ref().map(|issue| issue.number));
    assert_eq!(all, [first, second.clone(), third]);
    assert_eq!(store.issue_report(id, 8).unwrap(), Some(second));
    assert_eq!(store.issue_report(id, 10).unwrap(), None);
}

#[test]
fn a_report_of_an_earlier_version_is_about_the_only_issue_of_its_task() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let data = r#"{"marker":"<!-- nook task 1 5 -->","renamed":null,
            "comment":{"id":3,"text":"passed"},"labels":{"running":true},"is_gone":false,
            "problem":"No"}"#;
    let sql = "INSERT INTO issue_reports (task_id, data) VALUES (?1, ?2)";
    store.conn().execute(sql, (id.get(), data)).unwrap();

    let mut report = store.issue_report(id, 7).unwrap().unwrap();
    assert_eq!(report.describe_problem(Some(7)).as_deref(), Some("No"));
    report.problem = None;
    store.save_issue_report(id, &report).unwrap();
    assert_eq!(store.issue_reports_of(id).unwrap(), [report]);
}
