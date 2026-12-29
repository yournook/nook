//! What the log says of a question to the system that was slow, or that nobody waited for any longer.

use std::time::Duration;

use tokio::time::Instant;

/// From when on the log says how long an answer took. On a quiet machine, each takes some milliseconds.
const SLOW: Duration = Duration::from_secs(1);

/// A question that was asked. It is given up if it is dropped without an answer.
struct Question {
    /// What the system is to say, such as `which processes run`.
    what: String,
    asked: Instant,
    is_answered: bool,
}

/// What `ask` returns. The log says how long that took if it was slow or given up.
pub(super) async fn timed<T>(what: impl Into<String>, ask: impl Future<Output = T>) -> T {
    let mut question = Question {
        what: what.into(),
        asked: Instant::now(),
        is_answered: false,
    };
    let answer = ask.await;
    question.is_answered = true;
    answer
}

impl Drop for Question {
    fn drop(&mut self) {
        if let Some(said) = said(&self.what, self.asked.elapsed(), self.is_answered) {
            tracing::warn!("{said}");
        }
    }
}

/// What the log says of a question about `what` that `took` so long, if anything. One that was given up
/// before it was slow says nothing about the system: its answer was not needed anymore, or it began right
/// before the end.
fn said(what: &str, took: Duration, is_answered: bool) -> Option<String> {
    let seconds = took.as_secs_f64();
    (took >= SLOW).then(|| {
        if is_answered {
            format!("the system took {seconds:.1} s to say {what}")
        } else {
            format!("gave up after {seconds:.1} s: the system had not said {what}")
        }
    })
}

#[cfg(test)]
mod tests;
