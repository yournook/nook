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
    pub(crate) fn take(&mut self, plan: Box<T>) {
        self.said = Some(Ok(plan));
        self.is_drawn = false;
    }

    pub(crate) fn plan(&self) -> Option<&T> {
        match &self.said {
            Some(Ok(plan)) => Some(plan),
            _ => None,
        }
    }

    pub(crate) fn seen(&self) -> Option<&T> {
        self.plan().filter(|_| self.is_drawn)
    }
}

/// What the dialogs do with a preview, whatever it is of.
pub(crate) trait Answer {
    fn is_there(&self) -> bool;

    fn is_refused(&self) -> bool;

    fn reset(&mut self, refusal: Option<String>);

    fn set_drawn(&mut self, is_drawn: bool);
}

impl<T> Answer for Preview<T> {
    fn is_there(&self) -> bool {
        self.said.is_some()
    }

    fn is_refused(&self) -> bool {
        matches!(self.said, Some(Err(_)))
    }

    fn reset(&mut self, refusal: Option<String>) {
        self.said = refusal.map(Err);
    }

    fn set_drawn(&mut self, is_drawn: bool) {
        self.is_drawn = is_drawn;
    }
}
