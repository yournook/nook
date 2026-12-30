//! Running git in a process group that somebody else started, so that it can be stopped together
//! with the filters and other programs that it starts.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use crate::system::spawn;
use crate::system::supervisor::Joining;

/// The process group in which every git of a thread runs.
#[derive(Debug, Clone)]
struct Group {
    joining: Joining,
    id: u32,
    /// The directory for the files that they print to.
    printed: PathBuf,
}

thread_local! {
    /// That of this thread, if it is in [`in_group`]. The calls of git are deep in functions that
    /// others use too. One that did not get the group from there would not be stopped with it.
    static GROUP: RefCell<Option<Group>> = const { RefCell::new(None) };
}

/// Does `work`, in which every git joins the process group `id`, also one that `work` does not
/// start by itself. Once the group is being stopped, each further git fails to start.
///
/// What git prints goes through files in the directory `printed`, which has to exist by then. A
/// process that left the group could keep a pipe open, and `work` would wait for it.
pub(crate) fn in_group<T>(
    (joining, id): (Joining, u32),
    printed: &Path,
    work: impl FnOnce() -> T,
) -> T {
    /// Lets the thread start git as before, also after a panic.
    struct Leave;

    impl Drop for Leave {
        fn drop(&mut self) {
            GROUP.set(None);
        }
    }

    GROUP.set(Some(Group {
        joining,
        id,
        printed: printed.to_owned(),
    }));
    let _leave = Leave;
    work()
}

/// The process group that every git of this thread joins, if it is in [`in_group`].
pub(crate) fn group_of_thread() -> Option<u32> {
    GROUP.with_borrow(|group| group.as_ref().map(|group| group.id))
}

/// Starts `command` in the group of this thread, if there is one.
pub(crate) fn start(command: &mut Command) -> io::Result<Child> {
    match GROUP.with_borrow(Clone::clone) {
        Some(Group { joining, id, .. }) => joining.start(id, command),
        None => spawn::spawn_blocking(command),
    }
}

/// Like [`spawn::output_with`], but through files if this thread has a group.
pub(crate) fn output(command: &mut Command, input: Stdio) -> io::Result<Output> {
    let Some(Group { printed, .. }) = GROUP.with_borrow(Clone::clone) else {
        return spawn::output_with(command, input);
    };
    let [stdout, stderr] = ["git.stdout", "git.stderr"].map(|name| printed.join(name));
    command
        .stdin(input)
        .stdout(File::create(&stdout)?)
        .stderr(File::create(&stderr)?);
    let status = start(command)?.wait()?;
    // The next git gets new files, which nothing that is left of this one can write to.
    let read = |path: &Path| {
        let printed = fs::read(path)?;
        fs::remove_file(path).map(|()| printed)
    };
    Ok(Output {
        status,
        stdout: read(&stdout)?,
        stderr: read(&stderr)?,
    })
}

#[cfg(test)]
mod tests;
