//! What the app in Swift calls. It gets records that are ready to be drawn, so that it decides
//! nothing about a task itself: that is the work of [`nook_app_model`].
//!
//! Everything whose comment says that it blocks is called off the main thread.

// The code that UniFFI makes needs it. Nothing here is written with it.
#![allow(unsafe_code)]

mod act;
mod base;
mod board;
mod computer;
mod kept;
mod new_task;
mod pairing;
mod sending;
mod shell;
mod shown;
mod take_over;
mod talk;
mod task;
mod words;

uniffi::setup_scaffolding!();

/// What went wrong, in a sentence for a person.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum Problem {
    #[error("{says}")]
    Said { says: String },
    /// The task is not what the person was asked about anymore, and nothing was done. It has to be
    /// asked again.
    #[error("{says}")]
    GoneOn { says: String },
}

impl Problem {
    fn new(says: impl Into<String>) -> Self {
        Self::Said { says: says.into() }
    }
}

impl From<nook_app_model::Failure> for Problem {
    fn from(failure: nook_app_model::Failure) -> Self {
        if failure.asks_anew() {
            let says = failure.says().to_owned();
            return Self::GoneOn { says };
        }
        Self::new(failure.says())
    }
}

impl From<nook_app_link::Error> for Problem {
    fn from(error: nook_app_link::Error) -> Self {
        let said = nook_app_model::clean::one_line(&error.to_string());
        Self::new(nook_app_model::clean::sentence(&said) + ".")
    }
}
