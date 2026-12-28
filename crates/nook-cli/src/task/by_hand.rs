//! What `nook task recheck` says and asks before it takes over the commits that somebody added to
//! the branch of a task.

use nook_client::by_hand::{lost_commits, new_commits};
use nook_core::by_hand::ByHand;

use super::behind::confirm;
use crate::terminal::print;

/// How many commits of each kind are named. `nook status` names more.
const MOST: usize = 10;

/// Prints what is `found`, and asks before the task loses commits or gets some of which Nook cannot
/// tell that a person made them, unless the user said `yes` already. Whether they want it.
pub fn agrees(found: &ByHand, yes: bool) -> anyhow::Result<bool> {
    let lines = [new_commits(found, MOST), lost_commits(found, MOST)].concat();
    // Something is new or lost, so there is a line.
    print(&(lines.join("\n") + "\n"))?;
    if yes || !found.needs_a_yes() {
        return Ok(true);
    }
    let says = if found.is_rewritten() {
        "makes the task lose commits"
    } else {
        "takes over commits that may not be yours"
    };
    confirm(says, false)
}
