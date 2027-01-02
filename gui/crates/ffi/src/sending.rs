use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use nook_app_model::TaskKey;
use nook_words::say;

use crate::Problem;

/// The tasks for which something was sent that the computer has not answered. `None` is for a task
/// that is made. Two quick taps, or a sheet that is closed and opened again, send nothing twice.
#[derive(Default)]
pub(crate) struct Sending(Mutex<HashSet<Option<TaskKey>>>);

/// It is on its way as long as this lives.
pub(crate) struct OnItsWay<'a> {
    all: &'a Sending,
    about: Option<TaskKey>,
}

impl Sending {
    fn all(&self) -> MutexGuard<'_, HashSet<Option<TaskKey>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn has(&self, about: Option<&TaskKey>) -> bool {
        self.all().contains(&about.cloned())
    }

    pub(crate) fn begin(&self, about: Option<&TaskKey>) -> Result<OnItsWay<'_>, Problem> {
        let about = about.cloned();
        if !self.all().insert(about.clone()) {
            return Err(Problem::new(say!(
                "The last request is still on its way. Wait for its answer."
            )));
        }
        Ok(OnItsWay { all: self, about })
    }
}

impl Drop for OnItsWay<'_> {
    fn drop(&mut self) {
        self.all.all().remove(&self.about);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kept::tests::key;

    #[test]
    fn nothing_is_sent_twice_for_a_task_until_the_computer_has_answered() {
        let sending = Sending::default();
        let first = sending.begin(Some(&key(1))).ok().unwrap();
        assert!(sending.has(Some(&key(1))));
        assert!(sending.begin(Some(&key(1))).is_err());
        // The one that was refused does not end the first one.
        assert!(sending.begin(Some(&key(1))).is_err());

        assert!(sending.begin(Some(&key(2))).is_ok());
        assert!(sending.begin(None).is_ok());

        drop(first);
        assert!(!sending.has(Some(&key(1))));
        assert!(sending.begin(Some(&key(1))).is_ok());
    }
}
