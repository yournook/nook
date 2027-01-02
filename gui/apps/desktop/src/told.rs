//! What came of something that the person decided. They hear of it also if its window is closed or
//! away by then.

use gpui::{App, SystemNotification, Window};
use nook_app_model::Failure;
use nook_words::say;

use crate::nook::said;
use crate::shell::{say, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    what: String,
    /// What is wrong, if something is.
    why: Option<String>,
}

impl Told {
    #[must_use]
    pub fn done(what: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            why: None,
        }
    }

    #[must_use]
    pub fn wrong(what: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            why: Some(why.into()),
        }
    }

    #[must_use]
    pub fn failed(what: impl Into<String>, failure: &Failure) -> Self {
        Self::wrong(what, said(failure))
    }

    /// In the window if it can be seen, or else as a notification of the system.
    pub fn tell(self, window: Option<&mut Window>, cx: &mut App) {
        let Self { what, why } = self;
        match (window.filter(|window| window.is_visible()), why) {
            (Some(window), None) => say(what, window, cx),
            (Some(window), Some(why)) => warn(say!("{what} {why}", what, why), window, cx),
            (None, why) => cx.show_system_notification(SystemNotification {
                // So that it takes the place of no other one.
                tag: what.clone().into(),
                title: what.into(),
                body: why.unwrap_or_default().into(),
                actions: Vec::new(),
            }),
        }
    }

    /// For what was asked from no particular window.
    pub fn tell_in_front(self, cx: &mut App) {
        // Who asks can be in the middle of a change.
        cx.defer(move |cx| match cx.active_window() {
            Some(front) => {
                // It was there a moment ago.
                let _ = front.update(cx, |_, window, cx| self.tell(Some(window), cx));
            }
            None => self.tell(None, cx),
        });
    }
}
