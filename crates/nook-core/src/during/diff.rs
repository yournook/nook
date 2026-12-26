//! The diff that the gates get as `NOOK_DIFF` when an agent is about to end.
//!
//! It is made like the one for the checks, against the same commit and without what the commit
//! would leave out, but of the files as they are then. Nothing is committed for it: the agent goes
//! on afterwards, so its index, its branch, and the objects of the repository stay as they are.

use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::Error;
use crate::commit::{Comparison, write_diff};
use crate::config;
use crate::paths::DURING;
use crate::private;
use crate::refs::GitSettings;
use crate::store::EventStore;
use crate::task::TaskId;
use crate::task_git::{TaskGit, remove_dir};

/// What the diff is made from.
#[derive(Debug)]
pub(crate) struct Source<'a> {
    /// Git in the worktree, opened before the agent started.
    pub(crate) git: &'a Arc<TaskGit>,
    /// The Git settings from then.
    pub(crate) settings: &'a Arc<GitSettings>,
    /// The commit that the task branch started at.
    pub(crate) base_commit: &'a str,
    /// What the worktree was prepared with.
    pub(crate) config: &'a config::Worktree,
    /// Where to make it, from [`NookDir::during`](crate::paths::NookDir::during). No other run of
    /// any task has it.
    pub(crate) dir: PathBuf,
}

/// What Nook does with Git before a gate runs.
///
/// It can be given up and go on at any time after that, also while a later run of the task works.
/// So it shares nothing with the run that has a path: whatever it writes or deletes is in the
/// [directory of that run](Source::dir).
pub(super) struct Preparation {
    git: TaskGit,
    settings: Arc<GitSettings>,
    /// What to make the diff from, and where, if there is none yet.
    missing: Option<(Comparison, PathBuf)>,
}

impl Preparation {
    /// That for a gate of the task `id`. `has_diff` says whether there is a diff already.
    pub(super) fn new(
        store: &EventStore,
        id: TaskId,
        source: &Source<'_>,
        has_diff: bool,
    ) -> Result<Self, Error> {
        let missing = if has_diff {
            None
        } else {
            let compared = Comparison::read(store, id, source.base_commit, source.config)?;
            Some((compared, source.dir.clone()))
        };
        // Not that of the run, which deletes the index of the task when nobody has it anymore.
        let git = source.git.with_index(source.dir.join("index"));
        Ok(Self {
            git: git.map_err(not_made)?,
            settings: source.settings.clone(),
            missing,
        })
    }

    /// Fails if a Git setting changed since the agent started, as before a check. Returns the diff
    /// if there was none. This blocks.
    pub(super) fn run(mut self) -> Result<Option<Diff>, Error> {
        let Some((compared, dir)) = self.missing.take() else {
            return self.settings.ensure_unchanged(&self.git).map(|()| None);
        };
        // Git prints to files in there.
        let diff = Diff::create(dir).map_err(not_made)?;
        // Git can run a filter that the settings name.
        self.settings.ensure_unchanged(&self.git)?;
        diff.make(self.git, &compared).map_err(not_made)?;
        Ok(Some(diff))
    }
}

fn not_made(error: Error) -> Error {
    Error::failed("could not make the diff for the gates", error)
}

/// Deletes what is left in `dir`, the directory of a project, from every run of an earlier daemon.
/// A run whose Git could not be stopped can have left something although its task has ended.
pub(crate) fn remove_left(dir: &Path) {
    // There is none before the first task.
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().as_bytes().starts_with(DURING.as_bytes())
            && let Err(error) = remove_dir(&entry.path())
        {
            tracing::warn!(%error, "could not delete a diff that an earlier daemon left");
        }
    }
}

/// The directory with the diff. Deleted on drop.
#[derive(Debug)]
pub(super) struct Diff(PathBuf);

impl Diff {
    /// Creates the new directory `dir`, in which there is no diff yet.
    fn create(dir: PathBuf) -> Result<Self, Error> {
        // Left if an earlier one of this run could not be deleted.
        remove_dir(&dir)?;
        private::create_dir(&dir)
            .map_err(|error| Error::failed("could not create the directory of the diff", error))?;
        Ok(Self(dir))
    }

    /// Makes the diff with `git`, whose index is in the directory too.
    fn make(&self, mut git: TaskGit, compared: &Comparison) -> Result<(), Error> {
        let (objects, expected) = (self.0.join("objects"), compared.expected());
        let files = git.keep_files(objects, &compared.left_out, Some(&expected))?;
        let (_, start) = compared.start(&git)?;
        write_diff(&git, &start, &files, &self.path())
    }

    /// The file.
    pub(super) fn path(&self) -> PathBuf {
        self.0.join("task.diff")
    }
}

impl Drop for Diff {
    fn drop(&mut self) {
        if let Err(error) = remove_dir(&self.0) {
            tracing::warn!(%error, "could not delete the diff for the gates before an end");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo};

    use super::{Preparation, Source};
    use crate::config;
    use crate::error::describe;
    use crate::event::{BuiltOn, Event, UpdateConflict};
    use crate::refs::GitSettings;
    use crate::store::fixture::{Fixture, created};
    use crate::task_git::TaskGit;
    use crate::task_git::fixture::{Fixture as WithSubmodules, SUBMODULES};

    #[test]
    fn the_diff_has_all_work_since_the_base_commit_and_changes_nothing() {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write(".gitignore", "ignored\n").write("edited", "a\n");
        let base = repo.write("untouched", "a\n").commit("initial commit");
        repo.write("committed", "x\n").commit("by the agent");
        repo.write("staged", "x\n").git(&["add", "staged"]);
        repo.write("edited", "b\n").write("new", "x\n");
        repo.write("ignored", "x\n").write("copied", "x\n");

        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: Duration::from_mins(1),
            copy: vec!["copied".into()],
            shared: Vec::new(),
        };
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let git = Arc::new(TaskGit::open(repo.path(), home.path().join("index")).unwrap());
        let settings = Arc::new(GitSettings::read(&git).unwrap());
        let dir = home.path().join("during");
        let source = Source {
            git: &git,
            settings: &settings,
            base_commit: &base,
            config: &config,
            dir: dir.clone(),
        };
        // Left by an earlier one.
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("left"), "").unwrap();
        let before = || {
            let index = fs::read(repo.path().join(".git/index")).unwrap();
            let objects = repo.git(&["count-objects", "-v"]);
            (index, objects, repo.head())
        };
        let was = before();

        let preparation = Preparation::new(&store, id, &source, false).unwrap();
        let diff = preparation.run().unwrap().unwrap();

        assert_eq!(before(), was);
        assert!(!dir.join("left").exists());
        let path = diff.path();
        let files = repo.git(&["apply", "--numstat", path.to_str().unwrap()]);
        let expected = "1\t0\tcommitted\n1\t1\tedited\n1\t0\tnew\n1\t0\tstaged";
        assert_eq!(files, expected);
        drop(diff);
        assert!(!dir.exists());
    }

    /// Only the index of the worktree has what others changed there.
    #[test]
    fn the_diff_during_a_merge_in_a_sparse_checkout_has_no_changes_of_others() {
        for mode in [
            &["sparse-checkout", "set", "--cone", "app"][..],
            &["sparse-checkout", "set", "--no-cone", "/*", "!/other/"],
        ] {
            let (fixture, home) = (Fixture::new(), TempHome::new());
            let repo = TestRepo::init(home.path().join("repo"));
            repo.set_user().write("other/file", "a\n");
            let base = repo.write("code", "a\n").commit("initial commit");
            repo.git(&["switch", "--quiet", "--create", "others"]);
            let others = repo.write("other/file", "theirs\n").commit("others");
            repo.git(&["switch", "--quiet", "--detach", &base]);
            repo.git(mode);
            repo.write("code", "mine\n").git(&["add", "code"]);
            repo.git(&["commit", "--quiet", "--message", "mine"]);
            repo.git(&["merge", "--quiet", "--no-commit", &others]);

            let config = config::Worktree {
                base: None,
                setup: None,
                setup_timeout: Duration::from_mins(1),
                copy: Vec::new(),
                shared: Vec::new(),
            };
            let git = Arc::new(TaskGit::open(repo.path(), home.path().join("index")).unwrap());
            let source = Source {
                git: &git,
                settings: &Arc::new(GitSettings::read(&git).unwrap()),
                base_commit: &base,
                config: &config,
                dir: home.path().join("during"),
            };
            let mut store = fixture.open();
            let id = store.create_task(|_| created("nook/1")).unwrap().id;

            // Nook did not ask for it yet. The diff would say that the task takes it back.
            let preparation = Preparation::new(&store, id, &source, false).unwrap();
            let error = describe(&preparation.run().unwrap_err());
            let says = "a change of other/file is staged but not committed";
            assert!(error.contains(says), "{error}");

            let conflict = UpdateConflict {
                commit: base.clone(),
                built_on: BuiltOn {
                    start: others,
                    of: Vec::new(),
                    from_github: None,
                },
                files: Vec::new(),
            };
            let conflict = Event::UpdateConflicted(Box::new(conflict));
            store.record(id, conflict).unwrap();

            let preparation = Preparation::new(&store, id, &source, false).unwrap();
            let diff = preparation.run().unwrap().unwrap();

            let diff = fs::read_to_string(diff.path()).unwrap();
            assert!(diff.contains("+mine"), "{diff}");
            assert!(!diff.contains("other/file"), "{diff}");
        }
    }

    /// Git would run it to see whether something in there is not committed.
    #[test]
    fn no_program_of_a_submodule_runs_for_the_diff_and_another_commit_in_one_is_in_it() {
        for submodule in SUBMODULES {
            let (store, fixture) = (Fixture::new(), WithSubmodules::new());
            let (home, repo) = (fixture.home.path(), &fixture.repo);
            let base = repo.head();
            let config = config::Worktree {
                base: None,
                setup: None,
                setup_timeout: Duration::from_mins(1),
                copy: Vec::new(),
                shared: Vec::new(),
            };
            let mut store = store.open();
            let id = store.create_task(|_| created("nook/1")).unwrap().id;
            let git = Arc::new(fixture.git());
            let settings = Arc::new(GitSettings::read(&git).unwrap());
            let commit = fixture.commit_in("sub");
            repo.write(format!("{submodule}/file"), "y\n");
            fixture.has_run();

            let source = Source {
                git: &git,
                settings: &settings,
                base_commit: &base,
                config: &config,
                dir: home.join("during"),
            };
            let preparation = Preparation::new(&store, id, &source, false).unwrap();
            let diff = preparation.run().unwrap().unwrap();

            assert!(!fixture.has_run(), "{submodule}");
            let diff = fs::read_to_string(diff.path()).unwrap();
            let line = format!("\n+Subproject commit {commit}\n");
            assert!(diff.contains(&line), "{diff}");
            repo.git(&["status"]);
            assert!(fixture.has_run(), "git alone runs it");
        }
    }
}
