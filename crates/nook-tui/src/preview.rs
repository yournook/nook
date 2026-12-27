//! What a dialog shows before the user confirms it, and which the daemon has to say first.

/// What the daemon says would be done, and whether the user has it on the screen. Only
/// what they could see can be confirmed.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Preview<T> {
    /// What would be done, or why nothing can be. `None` until the daemon has answered.
    pub(crate) said: Option<Result<Box<T>, String>>,
    /// Whether the dialog was drawn since the answer came.
    is_drawn: bool,
}

impl<T> Default for Preview<T> {
    fn default() -> Self {
        Self {
            said: None,
            is_drawn: false,
        }
    }
}

impl<T> Preview<T> {
    /// Takes in what the daemon says. The user has not seen it yet.
    pub(crate) fn take(&mut self, said: Result<Box<T>, String>) {
        self.said = Some(said);
        self.is_drawn = false;
    }

    /// Records whether the dialog had room on the screen when it was drawn last.
    pub(crate) fn set_drawn(&mut self, is_drawn: bool) {
        self.is_drawn = is_drawn;
    }

    /// What would be done, if that is known.
    pub(crate) fn plan(&self) -> Option<&T> {
        match &self.said {
            Some(Ok(plan)) => Some(plan),
            _ => None,
        }
    }

    /// What would be done, if the user could see it.
    pub(crate) fn seen(&self) -> Option<&T> {
        self.plan().filter(|_| self.is_drawn)
    }

    /// Whether the daemon said why nothing can be done.
    pub(crate) fn is_refused(&self) -> bool {
        matches!(self.said, Some(Err(_)))
    }
}
