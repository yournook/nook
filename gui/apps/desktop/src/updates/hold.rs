//! What the app does not take from anybody by starting again.

use gpui::App;
use nook_app_model::TaskKey;
use nook_words::say;

use crate::devices::Devices;
use crate::nook::Nook;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Hold {
    /// What the person wrote about this task is in no file.
    Text(TaskKey),
    /// Somebody talks to an agent through this app.
    Device,
}

impl Hold {
    pub(super) fn now(cx: &App) -> Option<Self> {
        let text = Nook::read(cx).unsent().cloned().map(Self::Text);
        text.or_else(|| Devices::is_in_conversation(cx).then_some(Self::Device))
    }

    pub(super) fn says(&self, cx: &App) -> String {
        match self {
            Self::Text(key) => {
                let snapshot = Nook::read(cx).snapshot();
                let project = snapshot.project(&key.project);
                say!(
                    "What you wrote about task {id} of {project} is not sent. Send it or delete it, and nook starts again in the new version by itself.",
                    id = key.task,
                    project = project.map_or(key.project.as_str(), |project| &project.label)
                )
            }
            Self::Device => say!(
                "Somebody is in a conversation with an agent on a paired device. When that has ended, nook starts again in the new version by itself."
            )
            .to_owned(),
        }
    }
}
