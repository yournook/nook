//! Running git in a process group that somebody else started, so that it can be stopped together
//! with the filters and other programs that it starts.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use crate::spawn;
use crate::supervisor::Joining;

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

/// Starts `command` in the group of this thread, if there is one.
pub(super) fn start(command: &mut Command) -> io::Result<Child> {
    match GROUP.with_borrow(Clone::clone) {
        Some(Group { joining, id, .. }) => joining.start(id, command),
        None => spawn::spawn_blocking(command),
    }
}

/// Like [`spawn::output_with`], but through files if this thread has a group.
pub(super) fn output(command: &mut Command, input: Stdio) -> io::Result<Output> {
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
mod tests {
    use std::io::Read as _;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo, run_until_stopped};
    use rustix::process::{Pid, Signal, getpgrp, kill_process};

    use super::{Joining, in_group};
    use crate::git::git;

    /// The process group of a program that git starts.
    fn group_of_child(repo: &TestRepo) -> i32 {
        let alias = "alias.group=!ps -o pgid= -p $$";
        let printed = git(repo.path(), ["-c", alias, "group"]).text().unwrap();
        printed.trim().parse().unwrap()
    }

    #[test]
    fn git_is_in_the_group_only_during_the_work_also_after_a_panic() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let own = getpgrp().as_raw_nonzero().get();
        // Any group of this session will do, and there is no other one.
        let id = own.cast_unsigned();

        let worked = in_group((Joining::of(id), id), home.path(), || {
            // One that is read while it runs starts in another way.
            let alias = "alias.group=!ps -o pgid= -p $$";
            let git = git(repo.path(), ["-c", alias, "group"]);
            let mut printed = String::new();
            let mut streamed = git.stream(100, "").unwrap();
            streamed.read_to_string(&mut printed).unwrap();
            [group_of_child(&repo), printed.trim().parse().unwrap()]
        });
        assert_eq!(worked, [own; 2]);
        let left = ["git.stdout", "git.stderr"].map(|name| home.path().join(name).exists());
        assert_eq!(left, [false, false]);

        // A group without a process. Nobody can join it.
        let nobody = 0x3fff_fff0;
        let group = (Joining::of(nobody), nobody);
        let work = || in_group(group, home.path(), || group_of_child(&repo));
        assert!(catch_unwind(AssertUnwindSafe(work)).is_err());
        assert_eq!(group_of_child(&repo), own);
    }

    #[test]
    fn a_process_that_left_the_group_and_keeps_the_output_open_is_not_waited_for() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let runs = run_until_stopped();
        let alias = format!("alias.leave=!{runs} & echo $!; echo said >&2");
        let own = getpgrp().as_raw_nonzero().get().cast_unsigned();

        let (sender, ended) = mpsc::channel();
        // On a thread, because a git that waits for the process never ends.
        thread::spawn(move || {
            let left = in_group((Joining::of(own), own), home.path(), || {
                git(repo.path(), ["-c", &*alias, "leave"]).text().unwrap()
            });
            sender.send(left).unwrap();
        });

        // Long enough for every machine. A test that passes does not wait for it.
        let left = ended.recv_timeout(Duration::from_secs(60)).unwrap();
        let left = left.trim().parse().ok().and_then(Pid::from_raw).unwrap();
        kill_process(left, Signal::KILL).expect("it still ran");
    }
}
