//! What the worktree of a task takes on the disk, as the details show it.
//!
//! Nook measures after a run has ended, and it removes output that nobody needs. Nothing happens to
//! the task then that would make the UI read its results again. So as long as the details are open,
//! the UI asks for the last number every few seconds. The daemon answers from its memory and measures
//! nothing for that.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_client::text::{KEPT_ADVICE, one_line};
use nook_core::disk_use::DiskUse;
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::status::TaskDetails;
use nook_core::task::TaskId;

use super::{Details, Item, ItemId, Section, Show, Tone, section, sections};
use crate::app::App;
use crate::asker::{Ask, Got, Then};

/// How long after it has asked the UI asks again. What Nook has removed is offered for so long at
/// most.
const PAUSE: Duration = Duration::from_secs(5);

/// When the UI asked last for a number that it shows.
#[derive(Debug)]
pub(crate) struct Question {
    at: SystemTime,
    pub(crate) is_answered: bool,
}

impl Question {
    /// The question that is asked `now`.
    pub(crate) fn new(now: SystemTime) -> Self {
        Self {
            at: now,
            is_answered: false,
        }
    }

    /// Whether to ask again. It is never asked twice at the same time.
    pub(crate) fn is_due(&self, now: SystemTime) -> bool {
        // The clock can have been set back.
        let is_recent = now.duration_since(self.at).is_ok_and(|age| age < PAUSE);
        self.is_answered && !is_recent
    }
}

/// The last question about a task.
#[derive(Debug)]
pub(crate) struct Asked {
    project: ProjectName,
    task: TaskId,
    question: Question,
}

const WHAT_IT_MEANS: &str = "\
This is what the files take on the disk. What can go is what [worktree] reclaim names, and Nook \
removes it by itself when nobody has used the task for a while. The files can be clones of others, \
such as those of a cache, and then much less comes free.

Nook measures a worktree after a run, after it has removed output, and once a day, not because you \
look.";

/// What the worktree takes, if it was measured.
pub(super) fn disk(disk: Option<&DiskUse>) -> Option<Section> {
    let disk = disk?;
    let said = disk.describe();
    let text = format!("{said}\n\n{WHAT_IT_MEANS}");
    let item = Item {
        title: "what the worktree takes on the disk".to_owned(),
        found_at: Some(disk.measured_at),
        ..Item::new(ItemId::Disk, said, Show::Text(text))
    };
    Some(section("disk", Tone::Busy, vec![item]))
}

/// What Nook has moved out of the worktree and does not delete, if there is any.
pub(super) fn kept(places: &[PathBuf]) -> Option<Section> {
    let paths: Vec<_> = { places.iter() }
        .map(|place| one_line(&place.to_string_lossy()))
        .collect();
    let first = paths.first()?;
    let item = Item {
        right: paths.len().to_string(),
        title: "what Nook took out of the worktree and kept".to_owned(),
        ..Item::new(
            ItemId::KeptOutput,
            first.clone(),
            Show::Text(format!("{}\n\n{KEPT_ADVICE}\n", paths.join("\n"))),
        )
    };
    Some(section(
        "taken out of the worktree and kept",
        Tone::Waits,
        vec![item],
    ))
}

impl Details {
    /// Takes in what can change of `now` without a run or a decision.
    fn take_disk(&mut self, now: TaskDetails) {
        if let Some(results) = &mut self.reading.results {
            results.details.disk = now.disk;
            results.details.kept_output = now.kept_output;
            self.sections = sections(results, self.names_accounts);
        }
    }
}

impl App {
    /// Asks what the worktrees take that the open dialog or the open details are about: at once,
    /// and then each time that some time has passed since.
    pub(crate) fn follow_disk(&mut self) {
        self.follow_project_disk();
        let Some(task) = self.details.as_ref().map(|details| details.task) else {
            self.disk_asked = None;
            return;
        };
        let project = self.spaces.shown().project.clone();
        let same = self.disk_asked.as_ref();
        let same = same.filter(|asked| asked.project == project && asked.task == task);
        if same.is_some_and(|asked| !asked.question.is_due(self.clock)) {
            return;
        }
        self.disk_asked = Some(Asked {
            project: project.clone(),
            task,
            question: Question::new(self.clock),
        });
        let request = Request::ShowTask {
            project: project.clone(),
            task,
        };
        let then = Then::DiskOf { project, task };
        self.asks.push(Ask::daemon(request, then));
    }

    /// Takes in what the daemon said about `task`. If that is an error, the number from before
    /// stays, with its age.
    pub(crate) fn disk_of_answered(
        &mut self,
        project: &ProjectName,
        task: TaskId,
        got: Result<Got, String>,
    ) {
        let asked = self.disk_asked.as_mut();
        let Some(asked) = asked.filter(|it| it.project == *project && it.task == task) else {
            return;
        };
        asked.question.is_answered = true;
        // Others can have been opened meanwhile.
        let is_shown = self.spaces.shown().project == *project;
        let details = self.details.as_mut();
        let details = details.filter(|details| is_shown && details.task == task);
        if let (Ok(Got::Response(Response::TaskDetails(now))), Some(details)) = (got, details) {
            details.take_disk(*now);
        }
    }
}
