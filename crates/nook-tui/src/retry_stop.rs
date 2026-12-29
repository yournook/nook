//! What the UI says while the automatic retries of a project are stopped: about the project, about
//! each task that would be retried, and once to a user who looks elsewhere.

use nook_client::text::one_line;
use nook_core::hold::Hold;
use nook_core::protocol::Response;
use nook_core::retry_stop::RetryStop;
use nook_core::task::Task;

use crate::app::{App, Bottom};
use crate::form::sentence;
use crate::project_form::Change;
use crate::space::Space;

/// The mark of such a project: a hollow `■`, because less of it is stopped.
pub(crate) const MARK: &str = "□";

/// What a task says that would be retried, in the room of a card.
pub(crate) const HELD: &str = "retries stopped";

/// What a person can do about such a task, short enough for its details in 80 columns. For
/// [`fill`](crate::keys::fill).
pub(crate) const WHAT_TO_DO: &str = "<allow_retries> in the list allows all, <retry> only this";

/// What a retry by the user does to a task whose automatic one waits in the queue.
pub(crate) const TAKEN_OVER: [&str; 3] = [
    "The retry that waits in the queue becomes yours, and starts when it is its turn.",
    "The same agent goes on in its conversation if it can, and gets what you write.",
    "The automatic retries of the project stay stopped.",
];

/// That the retries are stopped, and why, without the full stop.
pub(crate) fn sentence_of(stop: RetryStop) -> String {
    sentence(&one_line(&stop.to_string()))
}

/// What happens once the retries of a project are allowed, which can be stopped itself.
pub(crate) fn what_follows(is_stopped: bool) -> &'static str {
    if is_stopped {
        "The count begins anew, and each task that has retries left is retried once you also start \
         the project."
    } else {
        "The count begins anew, and each task that has retries left is retried."
    }
}

/// Whether the task would be retried by itself if the retries of its project were not stopped.
pub(crate) fn is_held(overview: &Task) -> bool {
    overview.queue_hold.as_deref() == Some(&Hold::Retries)
}

/// Whether its retry waits in the queue already. A person can take it over with a retry.
pub(crate) fn is_held_in_the_queue(overview: &Task) -> bool {
    overview.state.is_pending() && is_held(overview)
}

impl App {
    /// Why the automatic retries of the project on the screen are stopped, if it is one and they
    /// are.
    pub(crate) fn retry_stop_to_end(&self) -> Option<RetryStop> {
        let is_one = self.spaces.shown_group().is_none();
        self.spaces.shown().live.retry_stop().filter(|_| is_one)
    }

    /// Asks before the automatic retries of the project that is chosen in the list are allowed
    /// again. Does nothing if they are not stopped.
    pub(crate) fn allow_retries_of_chosen(&mut self) {
        let mut chosen = self.spaces.on_the_board().into_iter();
        if self.retry_stop_to_end().is_some() {
            let project = self.spaces.shown().project.clone();
            self.open_project_form(Change::AllowRetries(project));
        } else if chosen.any(|space| space.live.retry_stop().is_some()) {
            let said = "Choose one project of the group to allow its automatic retries.";
            self.bottom = Bottom::Message(said.to_owned());
        }
    }
}

impl Space {
    /// Whether `message` says that the retries were stopped, or allowed, since this UI heard about
    /// them last. What it hears first was so before, and a daemon that is back says again what it
    /// said.
    pub(crate) fn hears_of_a_retry_stop(&mut self, message: &Response) -> bool {
        let Response::RetryStop { stop } = message else {
            return false;
        };
        let has_heard = std::mem::replace(&mut self.has_heard_of_retries, true);
        has_heard && *stop != self.live.retry_stop()
    }
}
