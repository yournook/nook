//! What no commit of nook may have of the worktree of a task.

use nook_protocol::config;

use super::History;
use crate::Error;
use crate::records::task::Task;
use crate::repository::prepared::made::LeftOut;
use crate::repository::task_git::ignored::Ignored;
use crate::system::error::describe;

impl History {
    /// Fails if this may leave out too little. Then nothing of the worktree may be committed.
    pub(crate) fn left_out(
        &self,
        task: &Task,
        config: &config::Worktree,
    ) -> Result<LeftOut, Error> {
        let ignored = self.ignored_before(task)?;
        Ok(LeftOut::new(config, self.placed.as_ref(), ignored))
    }

    /// What Git ignored before a teardown began in the worktree that the task still has. The
    /// teardown can have changed the rules. Empty if none began.
    pub(crate) fn ignored_before(&self, task: &Task) -> Result<Ignored, Error> {
        if self.teardowns < 1000 {
            return Ok(Ignored::default());
        }
        let noted = { self.ignored_at.as_deref() }
            .ok_or_else(|| Error::other("nothing says where it is noted"))
            .and_then(Ignored::read);
        noted.map_err(|error| {
            Error::refused(format!(
                "nook commits nothing of the worktree {}, because nobody can tell what Git ignored \
                 in it before its teardown began, such as a file with a secret: {}",
                task.worktree.display(),
                describe(&error)
            ))
        })
    }
}
