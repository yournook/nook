use nook_app_link::Rights;
use nook_app_model::TaskKey;
use nook_app_model::action::Do;
use nook_app_model::nook_protocol::event::Verdict;
use nook_app_model::nook_protocol::prompt::NewPrompt;
use nook_app_model::nook_protocol::protocol::Request;
use nook_app_model::nook_protocol::queue::Reschedule;

/// Whether the computer would accept the first request that `by` sends. The list of what a device
/// may do is that of the computer.
pub(crate) fn allows(rights: Rights, key: &TaskKey, by: Do) -> bool {
    let (project, task) = (key.project.clone(), key.task);
    rights.allows(&match by {
        Do::Talk => Request::StartConversation { project, task },
        Do::Approve | Do::Reject => Request::DecideTask {
            project,
            task,
            run: None,
            verdict: Verdict::Approved { reason: None },
        },
        Do::Stop => Request::Interrupt { project, task },
        Do::Change => Request::ChangeTask {
            project,
            task,
            change: Reschedule {
                priority: None,
                after: Vec::new(),
                not_after: Vec::new(),
                agent: None,
            },
        },
        Do::Fix => Request::PlanFix {
            project,
            task,
            adds: 0,
        },
        Do::Resume => Request::ResumeTask {
            project,
            task,
            prompt: None,
            or_retry: false,
        },
        Do::Retry => Request::RetryTask {
            project,
            task,
            prompt: None,
            agent: None,
        },
        Do::EditPrompt => Request::EditPrompt {
            project,
            task,
            new: NewPrompt {
                text: String::new(),
                expects: None,
            },
        },
        Do::DeclineResume => Request::DeclineResume { project, task },
        Do::Update => Request::UpdateTask { project, task },
        Do::Recheck => Request::RecheckTask {
            project,
            task,
            more_time: Vec::new(),
            seen: None,
        },
        Do::OpenPullRequest => Request::PlanPullRequest { project, task },
        Do::Merge => Request::PlanMerge { project, task },
        Do::ClosePullRequest => Request::ClosePullRequest {
            project,
            task,
            number: 0,
            reason: None,
        },
        Do::Clean => Request::CleanTask { project, task },
        Do::Drop => Request::DropTask {
            project,
            task,
            note: None,
        },
    })
}

#[cfg(test)]
mod tests {
    use nook_app_link::Rights;
    use nook_app_model::action::Do;

    use super::allows;
    use crate::kept::tests::key;

    #[test]
    fn a_device_that_only_looks_has_no_button_and_one_that_decides_has_all_but_the_conversation() {
        let decisions = [
            Do::Approve,
            Do::Reject,
            Do::Fix,
            Do::Resume,
            Do::Retry,
            Do::Merge,
            Do::Drop,
        ];
        for by in decisions {
            assert!(!allows(Rights::Look, &key(1), by), "{by:?}");
            assert!(allows(Rights::Decide, &key(1), by), "{by:?}");
            assert!(allows(Rights::Everything, &key(1), by), "{by:?}");
        }
        assert!(!allows(Rights::Decide, &key(1), Do::Talk));
        assert!(allows(Rights::Everything, &key(1), Do::Talk));
    }
}
