/// Only what the user could see can be confirmed.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Preview<T> {
    /// `None` until the daemon has answered.
    pub(crate) said: Option<Result<Box<T>, String>>,
    /// Since the answer came.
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

/// What the dialogs do with a preview of any kind.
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
