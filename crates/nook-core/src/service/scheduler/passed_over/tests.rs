use super::PassedOver;
use crate::repository::project::ProjectName;

#[test]
fn a_project_stays_noted_until_a_later_start_reads_it() {
    let [a, b]: [ProjectName; 2] = ["a", "b"].map(|name| name.parse().unwrap());
    let passed_over = PassedOver::default();
    assert!(passed_over.is_empty());
    assert!(passed_over.add(&a, "away"));

    let first = passed_over.count();
    assert!(passed_over.add(&b, "away"));
    let second = passed_over.count();
    passed_over.forget_until(first);
    assert!(!passed_over.is_empty());
    assert!(!passed_over.add(&b, "away"), "it is still noted");
    assert!(passed_over.add(&a, "away"), "it was forgotten");
    assert!(passed_over.add(&a, "not readable"), "the reason is another");

    passed_over.forget_until(second);
    assert!(!passed_over.add(&b, "away"));
    assert!(!passed_over.add(&a, "not readable"));
    passed_over.forget_until(passed_over.count());
    assert!(passed_over.is_empty());
}
