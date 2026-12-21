//! Tasks that ran more than once.

use nook_core::subscription::TaskOverview;

use super::*;

/// The board of [`like_the_design`], where some tasks of every group ran more than once,
/// with an issue and without one.
pub(crate) fn like_the_design_and_run_again() -> Vec<TaskOverview> {
    let (mut tasks, _) = like_the_design();
    for (id, runs) in [
        (10, 2),
        (12, 2),
        (15, 2),
        (17, 12),
        (19, 3),
        (20, 2),
        (23, 2),
    ] {
        by_id(&mut tasks, id).runs = runs;
    }
    tasks
}
