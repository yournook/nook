//! What is known of the checks of a task that ended before those that run now.
//!
//! If a daemon stops while the checks run, the next one runs them all again. The results from
//! before do not count for the task then, but they still tell whether a check changes its
//! result on the same code, and where one that ran out of time left its files.

use crate::records::status::CheckReport;

/// The checks that ended before those that run now.
#[derive(Debug, Clone, Copy, Default)]
pub struct EarlierChecks<'a> {
    /// Those whose results count for their run, oldest first.
    pub counted: &'a [CheckReport],
    /// Those that ended in a run before its checks began again, oldest first. No result of
    /// them is kept. One that may have been killed together with the daemon is not here.
    pub interrupted: &'a [CheckReport],
}

impl<'a> EarlierChecks<'a> {
    /// The last check that `is` holds for. That can be an interrupted one.
    pub(crate) fn last_result(self, is: impl Fn(&CheckReport) -> bool) -> Option<&'a CheckReport> {
        // The interrupted ones of a run ended before those that count. Of several with the
        // same run, `max_by_key` returns the last one.
        let all = self.interrupted.iter().chain(self.counted);
        all.filter(|check| is(check)).max_by_key(|check| check.run)
    }
}
