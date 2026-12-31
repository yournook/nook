//! What the log says of a question to the system that was slow or given up.

use std::time::Duration;

use tokio::time::Instant;

/// On a quiet machine, each answer takes some milliseconds.
const SLOW: Duration = Duration::from_secs(1);

/// It is given up if it is dropped without an answer.
struct Question {
    what: String,
    asked: Instant,
    is_answered: bool,
}

/// The log says how long `ask` took if it was slow or given up.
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
