//! How a dialog does what it asks about: after it could be read, once, and with a word about what
//! came of it, also if it is closed by then.

use std::time::{Duration, Instant};

use gpui::{App, Context, SharedString, WeakEntity, Window};
use nook_app_model::ask::Answer;
use nook_app_model::{Failure, Machine};

use crate::nook::{order, said};
use crate::told::Told;

/// For as long as this, nothing takes an enter: it was meant for what was there before, as when
/// somebody goes through the reasons in a hurry.
const NOT_READ_YET: Duration = Duration::from_millis(400);

/// When something was drawn first.
#[derive(Default)]
pub struct Drawn(Option<Instant>);

impl Drawn {
    /// Call it for each frame that shows it.
    pub fn draw(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        self.0.get_or_insert(now);
    }

    /// Whether an enter can be meant for it.
    #[must_use]
    pub fn takes_enter(&self, cx: &App) -> bool {
        is_read(self.0, cx.background_executor().now())
    }
}

#[derive(Default)]
pub struct Sending {
    /// What the dialog asks.
    drawn: Drawn,
    is_sent: bool,
    /// Why it did not work.
    pub problem: Option<SharedString>,
}

impl Sending {
    /// Call it for each frame that shows what the dialog asks.
    pub fn draw(&mut self, cx: &App) {
        self.drawn.draw(cx);
    }

    #[must_use]
    pub fn takes_enter(&self, cx: &App) -> bool {
        self.drawn.takes_enter(cx)
    }

    #[must_use]
    pub fn is_sent(&self) -> bool {
        self.is_sent
    }

    /// Returns whether it is the first time.
    pub fn begin(&mut self) -> bool {
        self.problem = None;
        !std::mem::replace(&mut self.is_sent, true)
    }

    /// The dialog can send something else.
    pub fn end(&mut self) {
        self.is_sent = false;
    }
}

fn is_read(drawn: Option<Instant>, now: Instant) -> bool {
    drawn.is_some_and(|drawn| now.saturating_duration_since(drawn) >= NOT_READ_YET)
}

pub trait Sends: Sized + 'static {
    fn sending(&mut self) -> &mut Sending;

    /// The dialog is still there and shows the `failure`.
    fn failed(&mut self, _failure: &Failure, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Sends the `work` unless something is on its way already. The dialog shows a failure. If it is
    /// closed by then, that is told after `failed`, such as `The project is not stopped.`. What is
    /// `done` is told in every case. `then` closes the dialog, which another one can cover.
    fn send<T: Send + 'static>(
        &mut self,
        failed: impl Into<String>,
        work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
        done: impl FnOnce(&T) -> Told + 'static,
        then: impl FnOnce(&WeakEntity<Self>, T, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sending().begin() {
            return;
        }
        let failed = failed.into();
        let end = move |dialog: &WeakEntity<Self>,
                        answer: Answer<T>,
                        mut window: Option<&mut Window>,
                        cx: &mut App| {
            let failure = match answer {
                Ok(answer) => {
                    done(&answer).tell(window.as_deref_mut(), cx);
                    if let Some(window) = window {
                        then(dialog, answer, window, cx);
                    }
                    return;
                }
                Err(failure) => failure,
            };
            let dialog = dialog.upgrade().zip(window.as_deref_mut());
            let Some((dialog, window)) = dialog else {
                return Told::failed(failed, &failure).tell(window, cx);
            };
            if !window.is_visible() {
                // The dialog waits there with the text.
                Told::failed(failed, &failure).tell(None, cx);
            }
            dialog.update(cx, |dialog, cx| {
                let sending = dialog.sending();
                sending.end();
                sending.problem = Some(said(&failure).into());
                dialog.failed(&failure, window, cx);
                cx.notify();
            });
        };
        order(work, end, window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_takes_no_enter_before_it_can_be_read() {
        let now = Instant::now();
        assert!(!is_read(None, now));
        assert!(!is_read(Some(now), now));
        assert!(!is_read(Some(now), now + Duration::from_millis(150)));
        assert!(is_read(Some(now), now + NOT_READ_YET));
    }

    #[test]
    fn nothing_is_sent_twice() {
        let mut sending = Sending::default();
        assert!(sending.begin());
        assert!(!sending.begin());
        sending.end();
        assert!(sending.begin());
    }
}
