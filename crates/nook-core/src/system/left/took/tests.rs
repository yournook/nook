use tokio::time::{sleep, timeout};

use super::*;
use crate::system::logging::logged;

#[test]
fn only_a_slow_answer_and_one_that_never_came_are_told() {
    let ms = Duration::from_millis;
    for (took, is_answered, expected) in [
        (ms(0), true, None),
        (ms(999), true, None),
        (ms(1000), true, Some("the system took 1.0 s to say this")),
        (ms(2340), true, Some("the system took 2.3 s to say this")),
        (ms(999), false, None),
        (
            ms(1000),
            false,
            Some("gave up after 1.0 s: the system had not said this"),
        ),
        (
            ms(5120),
            false,
            Some("gave up after 5.1 s: the system had not said this"),
        ),
    ] {
        let said = said("this", took, is_answered);
        assert_eq!(said.as_deref(), expected, "{took:?} {is_answered}");
    }
}

/// So the next log says by itself which question was slow, and how slow (#665).
#[test]
fn the_log_says_which_question_was_slow_or_given_up() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let ((), log) = logged(|| {
        runtime.block_on(async {
            let second = Duration::from_secs(1);
            assert_eq!(timed("what is quick", async { 7 }).await, 7);
            timed("what is slow", sleep(second * 2)).await;
            let hangs = timed("what hangs", std::future::pending::<()>());
            timeout(second * 3, hangs).await.unwrap_err();
        });
    });
    assert!(!log.contains("what is quick"), "{log}");
    for expected in [
        "the system took 2.0 s to say what is slow",
        "gave up after 3.0 s: the system had not said what hangs",
    ] {
        assert!(log.contains(expected), "{log}");
    }
}
