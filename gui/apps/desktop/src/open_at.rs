//! Where the app goes on after it has started again in a new version, as an argument for the program.

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use gpui::{App, Global};
use nook_app_model::nook_protocol::project::ProjectName;
use nook_app_model::nook_protocol::project::group::GroupId;
use nook_app_model::{MachineId, Scope, TaskKey};
use serde::{Deserialize, Serialize};

use crate::mac;
use crate::nook::Nook;
use crate::shell::Shell;

const OPTION: &str = "--open-at";

/// Waits for the end of the process `$0`, because there is one app at a time, and becomes the
/// command after it.
const AFTER: &str = r#"while kill -0 "$0" 2>/dev/null; do sleep 0.1; done; exec "$@""#;

/// An older version can have written it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenAt {
    /// `None` for the one that the app runs on.
    machine: Option<MachineId>,
    project: Option<ProjectName>,
    group: Option<GroupId>,
    task: Option<TaskKey>,
    /// The app was only in the menu bar.
    pub is_hidden: bool,
    /// The person was in another app.
    is_behind: bool,
}

impl Global for OpenAt {}

impl OpenAt {
    #[must_use]
    pub fn now(cx: &mut App) -> Self {
        let window = cx.windows().first().copied();
        let is_away = window.is_none_or(|window| {
            let is_away = window.update(cx, |_, window, _| mac::is_away(window));
            is_away.unwrap_or(true)
        });
        let machine = Nook::read(cx).machine().id();
        let at = Self {
            machine: Some(machine).filter(|it| *it != MachineId::this_computer()),
            is_hidden: is_away,
            is_behind: cx.active_window().is_none(),
            ..Self::default()
        };
        let Some(shell) = Shell::current(cx) else {
            return at;
        };
        let shell = shell.read(cx);
        let (project, group) = match shell.scope() {
            Scope::All => (None, None),
            Scope::Project(name) => (Some(name.clone()), None),
            Scope::Group(id) => (None, Some(id.clone())),
        };
        let task = shell.chosen().cloned();
        Self {
            project,
            group,
            task,
            ..at
        }
    }

    /// What the arguments of this program say, if they say it.
    #[must_use]
    pub fn read(mut args: impl Iterator<Item = String>) -> Option<Self> {
        args.find(|arg| arg == OPTION)?;
        serde_json::from_str(&args.next()?).ok()
    }

    /// To this task on its board.
    pub(crate) fn of(key: TaskKey) -> Self {
        Self {
            project: Some(key.project.clone()),
            task: Some(key),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn machine(&self) -> Option<&MachineId> {
        self.machine.as_ref()
    }

    #[must_use]
    pub fn scope(&self) -> Scope {
        match (&self.project, &self.group) {
            (Some(project), _) => Scope::Project(project.clone()),
            (None, Some(group)) => Scope::Group(group.clone()),
            (None, None) => Scope::All,
        }
    }

    #[must_use]
    pub fn task(&self) -> Option<&TaskKey> {
        self.task.as_ref()
    }

    /// Opens `bundle` once this process has ended.
    pub fn open_later(&self, bundle: &Path) -> io::Result<()> {
        let mut open = self.opener(std::process::id(), Path::new("/usr/bin/open"), bundle)?;
        open.spawn().map(drop)
    }

    fn opener(&self, after: u32, open: &Path, bundle: &Path) -> io::Result<Command> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", AFTER, &after.to_string()]).arg(open);
        if self.is_behind || self.is_hidden {
            command.arg("-g");
        }
        command.arg(bundle).args(["--args", OPTION]);
        command.arg(serde_json::to_string(self)?);
        command.stdin(Stdio::null());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        Ok(command)
    }
}

/// `nook.app` of the program in it.
#[must_use]
pub fn bundle_of(program: &Path) -> Option<&Path> {
    let bundle = program.ancestors().nth(3)?;
    (bundle.extension()? == "app").then_some(bundle)
}

#[cfg(test)]
mod tests;
