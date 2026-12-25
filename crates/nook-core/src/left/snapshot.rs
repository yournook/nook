//! What runs at one moment, to find out for many tasks which of them left something without
//! asking the system for each one.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(not(target_os = "linux"))]
use super::macos::{running, working_dirs};
use super::stop::{Owner, Running};
#[cfg(target_os = "linux")]
use super::stop::{running, working_dirs};

/// The processes that ran when it was taken. A signal needs a new look, because the ID of a
/// process can be that of another one by then.
pub(crate) struct Snapshot {
    running: Vec<Running>,
    /// Where they work, as far as the system says it.
    dirs: HashMap<u32, PathBuf>,
}

impl Snapshot {
    /// # Errors
    ///
    /// Fails if the processes cannot be listed.
    pub(crate) async fn take() -> io::Result<Self> {
        let mut running = running().await?;
        forget_environments_of_no_task(&mut running);
        let ids = running.iter().map(|running| running.process.pid).collect();
        let dirs = working_dirs(ids).await.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not find where processes work");
            HashMap::new()
        });
        Ok(Self { running, dirs })
    }

    /// Whether a process belongs to `owner`, wherever it works.
    pub(crate) fn has_any_of(&self, owner: &Owner) -> bool {
        self.running.iter().any(|running| owner.owns(running))
    }

    /// The IDs of the processes that work in `dir`, a path without links, but do not provably
    /// belong to `owner`.
    pub(crate) fn others_in(&self, dir: &Path, owner: &Owner) -> Vec<u32> {
        let others = self.running.iter().filter(|running| !owner.owns(running));
        let ids = others.map(|running| running.process.pid);
        ids.filter(|id| self.dirs.get(id).is_some_and(|it| it.starts_with(dir)))
            .collect()
    }
}

/// Most processes are of no task, and their environments would be searched for each task.
fn forget_environments_of_no_task(running: &mut [Running]) {
    for running in running {
        if !running.environment.contains("NOOK_TASK_ID=") {
            running.environment.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::LeftProcess;
    use crate::task::TaskId;
    use crate::task_dir::Whose;

    fn process(pid: u32) -> LeftProcess {
        LeftProcess {
            pid,
            command: "server".to_owned(),
            started: Some("then".to_owned()),
        }
    }

    #[test]
    fn an_owner_has_only_its_own_processes() {
        let snapshot = Snapshot {
            running: vec![Running {
                process: process(4242),
                environment: String::new(),
            }],
            dirs: HashMap::new(),
        };
        for (pid, is_its_own) in [(4242, true), (4243, false)] {
            let dir = Path::new("/w");
            let owner = Owner::new(
                Whose::Task(TaskId::new(1).unwrap()),
                dir,
                dir,
                vec![process(pid)],
            );
            assert_eq!(snapshot.has_any_of(&owner), is_its_own, "{pid}");
        }
    }

    #[test]
    fn only_the_environment_of_a_task_is_kept() {
        let of_a_task = "HOME=/h NOOK_TASK_ID=7";
        let mut running = [of_a_task, "HOME=/h"].map(|environment| Running {
            process: process(4242),
            environment: environment.to_owned(),
        });

        forget_environments_of_no_task(&mut running);

        assert_eq!(running.map(|it| it.environment), [of_a_task, ""]);
    }
}
