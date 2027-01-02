//! Each request that acts on a task, with the run that the client showed.

use crate::event::Verdict;
use crate::line_note::{LinePlace, Side};
use crate::prompt::NewPrompt;
use crate::protocol::samples::Samples;
use crate::protocol::{ErrorCode, Request, Response};
use crate::queue::{Priority, Reschedule};
use crate::reason::event::samples::sample_reasons;
use crate::task::TaskId;

#[must_use]
pub fn all() -> Samples {
    let (project, task) = ("app".parse().unwrap(), TaskId::new(7).unwrap());
    let run = Some(2);
    macro_rules! seen {
        ($kind:ident { $($field:ident: $value:expr),* $(,)? }) => {
            Request::$kind { project: Clone::clone(&project), task, run, $($field: $value),* }
        };
    }
    let requests = vec![
        seen!(FinishSession {}),
        seen!(Interrupt {}),
        seen!(StopTask {}),
        seen!(ChangeTask {
            change: Reschedule {
                priority: Some(Priority::Urgent),
                agent: None,
                after: Vec::new(),
                not_after: Vec::new(),
            },
        }),
        seen!(EditPrompt {
            new: NewPrompt {
                text: "fix the lint".to_owned(),
                expects: None,
            },
        }),
        seen!(DeclineResume {}),
        seen!(CleanTask {}),
        seen!(DropTask { note: None }),
        seen!(DecideTask {
            verdict: Verdict::Approved { reason: None },
        }),
        seen!(RecheckTask {
            more_time: Vec::new(),
            seen: None,
        }),
        seen!(UpdateTask {}),
        seen!(RetryTask {
            prompt: None,
            agent: None,
        }),
        seen!(ResumeTask {
            prompt: None,
            or_retry: false,
        }),
        seen!(FixTask {
            faults: Vec::new(),
            prompt: "fix the lint".to_owned(),
            as_of: 12,
            agent: None,
        }),
        seen!(StartConversation {}),
        seen!(HoldMerge {
            held: false,
            shown: Vec::new(),
        }),
        seen!(NoteLine {
            place: LinePlace {
                path: "src/lib.rs".to_owned(),
                line: 12,
                side: Side::New,
            },
            text: "Name it.".to_owned(),
        }),
        seen!(SeeReasons {
            reasons: sample_reasons(),
        }),
        seen!(ClosePullRequest {
            number: 41,
            reason: None,
        }),
    ];
    Samples {
        requests,
        responses: vec![Response::error(
            ErrorCode::TaskRanAgain { last: 4 },
            "task 7 ran again since you looked at it",
        )],
        ..Samples::default()
    }
}
