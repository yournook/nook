//! The tests with a repository are in `by_hand/tests/pushed.rs`.

use super::Wait;

#[test]
fn a_start_that_fails_is_tried_again_soon_and_then_about_once_a_minute() {
    let mut pauses = Vec::new();
    let mut last: Option<Wait> = None;
    for _ in 0..40 {
        let wait = Wait::after(last.as_ref(), "c1".to_owned(), "no slot".to_owned());
        pauses.push(wait.pause);
        last = Some(wait);
    }
    assert_eq!(pauses[..5], [0, 1, 3, 5, 5]);
    assert_eq!(pauses[39], 5);
}
