use nook_core::pull_request::RerunAnswer;
use nook_core::task::TaskId;

use super::summary;

#[test]
fn the_checks_that_do_not_run_again_are_named_too() {
    let id = TaskId::new(3).unwrap();
    let mut answer = RerunAnswer {
        checks: vec!["test".to_owned(), "lint\u{1b}".to_owned()],
        elsewhere: Vec::new(),
        unknown: Vec::new(),
        refused: None,
    };
    let first = "GitHub runs again for task 3: test, lint\\u{1b}\n";
    assert_eq!(summary(id, &answer), first);

    answer.elsewhere.push("coverage".to_owned());
    answer.unknown.push("Test Results".to_owned());
    answer.refused = Some("too old".to_owned());
    let rest = "GitHub refused the others: too old\n\
                only their own app can run these again: coverage\n\
                Nook does not know whether these run again: Test Results\n";
    assert_eq!(summary(id, &answer), format!("{first}{rest}"));
}
