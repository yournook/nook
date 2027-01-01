//! How a dialog does what it asks about: after it could be read, once, and with a word about what
//! came of it, also if it is closed by then.

use std::time::{Duration, Instant};

use gpui::{App, Context, SharedString, WeakEntity, Window};
use nook_app_model::Machine;
use nook_app_model::ask::Answer;

use crate::nook::{order, said};
use crate::shell::warn;

/// For as long as this, a dialog takes no enter: it was meant for what was there before, as when
/// somebody goes through the reasons in a hurry.
const NOT_READ_YET: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Sending {
    /// When what it asks was drawn first.
    drawn: Option<Instant>,
    is_sent: bool,
    /// Why it did not work.
    pub problem: Option<SharedString>,
}

impl Sending {
    /// Call it for each frame that shows what the dialog asks.
    pub fn draw(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        self.drawn.get_or_insert(now);
    }

    #[must_use]
    pub fn takes_enter(&self, cx: &App) -> bool {
        is_read(self.drawn, cx.background_executor().now())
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

    /// Sends the `work` unless something is on its way already. The dialog shows a failure. If it is
    /// closed by then, the window says it after `failed`, such as `The project is not stopped.`.
    /// `done` closes the dialog, which another one can cover.
    fn send<T: Send + 'static>(
        &mut self,
        failed: impl Into<String>,
        work: impl FnOnce(&Machine) -> Answer<T> + Send + 'static,
        done: impl FnOnce(&WeakEntity<Self>, T, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sending().begin() {
            return;
        }
        let failed = failed.into();
        let then = move |dialog: &WeakEntity<Self>, answer, window: &mut Window, cx: &mut App| {
            let why = match answer {
                Ok(answer) => return done(dialog, answer, window, cx),
                Err(failure) => said(&failure),
            };
            let shown = dialog.update(cx, |dialog, cx| {
                let sending = dialog.sending();
                sending.end();
                sending.problem = Some(why.clone().into());
                cx.notify();
            });
            if shown.is_err() {
                warn(format!("{failed} {why}"), window, cx);
            }
        };
        order(work, then, window, cx);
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
