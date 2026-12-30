//! That the tasks start in the end is tested in `share/tests.rs`.

use super::PassedOver;
use crate::repository::project::ProjectName;

#[test]
fn a_project_stays_noted_until_a_later_start_reads_it() {
    let [a, b]: [ProjectName; 2] = ["a", "b"].map(|name| name.parse().unwrap());
    let passed_over = PassedOver::default();
    assert!(passed_over.is_empty());
    assert!(passed_over.add(&a, "away"));

    // One start begins, and another one passes over `b` before the first one is over.
    let first = passed_over.count();
    assert!(passed_over.add(&b, "away"));
    let second = passed_over.count();
    passed_over.forget_until(first);
    assert!(!passed_over.is_empty());
    assert!(!passed_over.add(&b, "away"), "it is still noted");
    assert!(passed_over.add(&a, "away"), "it was forgotten");
    assert!(passed_over.add(&a, "not readable"), "the reason is another");

    // Each was passed over again since then.
    passed_over.forget_until(second);
    assert!(!passed_over.add(&b, "away"));
    assert!(!passed_over.add(&a, "not readable"));
    passed_over.forget_until(passed_over.count());
    assert!(passed_over.is_empty());
}
