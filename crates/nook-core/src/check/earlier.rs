//! What is known of the checks of a task that ended before those that run now.
//!
//! If a daemon stops while the checks run, the next one runs them all again. The results from
//! before do not count for the task then, but they still tell whether a check changes its
//! result on the same code, and where one that ran out of time left its files.

use crate::event::CheckOutcome;
use crate::status::CheckReport;

/// The checks that ended before those that run now.
#[derive(Debug, Clone, Copy, Default)]
pub struct EarlierChecks<'a> {
    /// Those whose results count for their run, oldest first.
    pub counted: &'a [CheckReport],
    /// Those that ended in a run before its checks began again, oldest first. No result of
    /// them is kept.
    pub interrupted: &'a [CheckReport],
}

impl<'a> EarlierChecks<'a> {
    /// The last check that `is` holds for and whose result says something about its gate. That
    /// can be an interrupted one, unless it may have been killed together with the daemon.
    pub(crate) fn last_result(self, is: impl Fn(&CheckReport) -> bool) -> Option<&'a CheckReport> {
        let interrupted = self.interrupted.iter().filter(|check| !was_killed(check));
        // The interrupted ones of a run ended before those that count. Of several with the
        // same run, `max_by_key` returns the last one.
        let all = interrupted.chain(self.counted);
        all.filter(|check| is(check)).max_by_key(|check| check.run)
    }
}

/// Whether a signal ended the check, and not Nook at its limit. What stops the daemon can send
/// the signal, such as the shutdown of the machine, and reach the check first.
fn was_killed(check: &CheckReport) -> bool {
    check.result.outcome == CheckOutcome::Failed && check.result.exit_code.is_none()
}
