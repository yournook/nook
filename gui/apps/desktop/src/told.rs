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
    is_wrong: bool,
    why: Option<String>,
}

impl Told {
    #[must_use]
    pub fn done(what: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            is_wrong: false,
            why: None,
        }
    }

    /// The sentence also says why.
    #[must_use]
    pub fn refused(what: impl Into<String>) -> Self {
        Self {
            is_wrong: true,
            ..Self::done(what)
        }
    }

    #[must_use]
    pub fn wrong(what: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            why: Some(why.into()),
            ..Self::refused(what)
        }
    }

    #[must_use]
    pub fn failed(what: impl Into<String>, failure: &Failure) -> Self {
        Self::wrong(what, said(failure))
    }

    /// In the window if it can be seen, or else as a notification of the system.
    pub fn tell(self, window: Option<&mut Window>, cx: &mut App) {
        let Self {
            what,
            is_wrong,
            why,
        } = self;
        match (window.filter(|window| window.is_visible()), why) {
            (Some(window), None) if is_wrong => warn(what, window, cx),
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
}
