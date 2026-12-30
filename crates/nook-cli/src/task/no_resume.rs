//! `nook task no-resume`: keeping Nook from resuming a task once a limit is over.

use clap::Args;
use nook_core::records::task::TaskId;
use nook_core::service::protocol::Request;

use crate::Here;

/// Keep Nook from resuming a task by itself once the limit of its plan is over.
///
/// When an agent stops at a limit of its plan and says when that is over, Nook resumes the
/// task a minute after that. `nook status` says when. After this command, the task waits
/// for you instead, and says so.
///
/// It is refused, and nothing changes, if the task does not wait for the end of a limit.
/// `nook task resume` resumes the task whenever you want, also before the limit is over. If
/// its agent stops at a limit after that, Nook resumes it by itself again.
#[derive(Debug, Args)]
pub struct NoResumeArgs {
    /// The ID of the task.
    task_id: TaskId,
}

pub fn no_resume(here: &mut Here, args: &NoResumeArgs) -> anyhow::Result<()> {
    let id = args.task_id;
    here.connection.request_task(&Request::DeclineResume {
        project: here.name(),
        task: id,
    })?;
    println!("task {id} waits for you now, and Nook does not resume it by itself");
    Ok(())
}
