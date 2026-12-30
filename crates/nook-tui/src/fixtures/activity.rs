//! What is quiet, and agents that wait for the user.

use std::time::Duration;

use nook_protocol::activity::Activity;
use nook_protocol::protocol::{Response, TaskActivity};
use nook_protocol::task::{Task, TaskId, TaskState};

use super::*;
use crate::app::{App, Update};

/// What runs, which has printed nothing for `seconds`.
fn activity(seconds: u64, waits_for_user: bool) -> Activity {
    Activity {
        last_output: Some(now() - Duration::from_secs(seconds)),
        last_operation: None,
        waits_for_user,
    }
}

/// `overview`, in which what runs has printed nothing for `seconds`.
pub(crate) fn quiet_for(mut overview: Task, seconds: u64) -> Task {
    overview.activity = Some(activity(seconds, false));
    overview
}

/// Task `id` with a conversation of ten minutes, in which it is the user's turn.
pub(crate) fn waits_for_the_user(id: u64) -> Task {
    let mut overview = task(id, TaskState::Running, "the worktree is ready", 600);
    overview.interactive = true;
    overview.activity = Some(activity(240, true));
    overview
}

/// Tells the app that the agent of task `id` printed something `seconds` ago, and
/// whether it waits for the user.
pub(crate) fn act(app: &mut App, id: u64, seconds: u64, waits_for_user: bool) {
    let message = Response::Activity(TaskActivity {
        task: TaskId::new(id).unwrap(),
        activity: activity(seconds, waits_for_user),
    });
    from_daemon(app, Update::Message(message));
}

/// The board of [`like_the_design`] with a conversation about task 18 that waits for the
/// user, an agent that is quiet beside one that is not, and a gate that is quiet.
pub(crate) fn like_the_design_and_quiet() -> Vec<Task> {
    let (mut tasks, _) = like_the_design();
    // Task 18 has its slot.
    tasks.retain(|overview| overview.state != TaskState::Preparing);
    for (id, seconds) in [(19, 60), (20, 5), (21, 240)] {
        by_id(&mut tasks, id).activity = Some(activity(seconds, false));
    }
    let talk = by_id(&mut tasks, 18);
    let waits = waits_for_the_user(18);
    (talk.state, talk.reason, talk.activity) = (waits.state, waits.reason, waits.activity);
    talk.interactive = true;
    (talk.state_since, talk.previous_state) = (waits.state_since, Some(TaskState::NeedsReview));
    talk.runs = 2;
    tasks
}
