use nook_app_link::Rights;
use nook_app_model::TaskKey;
use nook_app_model::action::Do;
use nook_app_model::nook_protocol::event::Verdict;
use nook_app_model::nook_protocol::prompt::NewPrompt;
use nook_app_model::nook_protocol::protocol::Request;
use nook_app_model::nook_protocol::queue::Reschedule;

/// All that a device may do with these rights. Each of them is explained by what it adds to the one
/// before it, and as it is said on the computer.
pub(crate) fn explain(rights: Rights) -> String {
    let all = Rights::ALL.iter().filter(|&&it| it <= rights);
    let all: Vec<&str> = all.map(|it| it.explanation()).collect();
    all.join(" ").replace("on this computer", "on the computer")
}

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

    use super::explain;

    #[test]
    fn the_most_rights_say_everything_that_the_least_say() {
        let [look, decide, everything] = Rights::ALL.map(explain);
        assert!(decide.starts_with(&look) && everything.starts_with(&decide));
        assert!(
            everything.contains("run anything on the computer"),
            "{everything}"
        );
    }
}
