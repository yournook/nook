//! Refusing to start a task with a Git that is too old.
//!
//! A person who asks for a start is told, and nothing is recorded. What Nook goes on with by
//! itself, such as the queue, an automatic retry, or a resume after a usage limit, is not refused,
//! or each task would say the same. An agent still starts only if its Git cannot push, see
//! [`crate::repository::no_push`].

use super::Scheduler;
use crate::Error;
use crate::records::config::Config;
use crate::repository::git::ensure_new_enough;

impl Scheduler {
    /// Fails if a Git is too old: the one that Nook runs itself, or the one that the tasks of the
    /// project with `config` have, which can be another one.
    pub(super) fn ensure_git(&self, config: &Config) -> Result<(), Error> {
        ensure_new_enough(None)?;
        let of_tasks = self.0.environment.with_overrides(&config.env);
        ensure_new_enough(Some(&of_tasks))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::fs;
    use std::path::Path;

    use nook_test_support::{TempHome, write_executable};

    use crate::records::task::TaskState;
    use crate::service::scheduler::PlannedTask;
    use crate::service::scheduler::fixture::{App, DO_NOTHING};

    /// How the message begins if the tasks have the Git of [`put_old_git`].
    pub(in crate::service::scheduler) const TOO_OLD: &str = "Git 2.42.4 is too old for Nook, which needs \
                                                    2.43 or later; it is the one that the tasks \
                                                    find, ";

    /// Puts a `git` into `bin` that calls itself 2.42.4.
    pub(in crate::service::scheduler) fn put_old_git(bin: &Path) {
        let git = "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\n\
                   case \" $* \" in *\" version \"*) exec echo 'git version 2.42.4' ;; esac\n\
                   exec git \"$@\"\n";
        write_executable(&bin.join("git"), git);
    }

    /// A project whose agent runs `command`, and whose tasks look for Git in the directory `bin`
    /// of its home first.
    fn with_other_git(command: &str) -> App {
        let config = DO_NOTHING.replacen("\"true\"", &format!("\"{command}\""), 1);
        let home = TempHome::new();
        let bin = home.path().join("bin");
        fs::create_dir(&bin).unwrap();
        put_old_git(&bin);
        let env = format!("[env]\nPATH = \"{}:/usr/bin:/bin\"\n", bin.display());
        App::in_home(home, &format!("{config}{env}"))
    }

    #[tokio::test]
    async fn no_task_is_created_with_an_old_git_until_there_is_a_newer_one() {
        let app = with_other_git("true");

        let one = app.scheduler.request(app.new_task()).await.unwrap_err();
        assert!(one.to_string().starts_with(TOO_OLD), "{one}");
        for only_check in [true, false] {
            let planned = PlannedTask {
                prompt: Some("a prompt".to_owned()),
                ..PlannedTask::default()
            };
            let project = app.project.clone();
            let several = app
                .scheduler
                .request_all(project, vec![planned], only_check, None);
            let several = several.await.unwrap_err();
            assert!(several.to_string().starts_with(TOO_OLD), "{several}");
        }
        assert_eq!(app.open_store().tasks().unwrap(), []);

        fs::remove_file(app.home.path().join("bin/git")).unwrap();
        // Its agent changes nothing.
        assert_eq!(app.run("a prompt").await.state, TaskState::NeedsReview);
    }

    #[tokio::test]
    async fn a_task_is_not_run_again_with_an_old_git_until_there_is_a_newer_one() {
        let app = with_other_git("false");
        let git = app.home.path().join("bin/git");
        fs::remove_file(&git).unwrap();
        let task = app.run("a prompt").await;
        put_old_git(git.parent().unwrap());

        let retry = || {
            app.scheduler
                .retry(app.project.clone(), task.id, None, None)
        };
        let retried = retry().await.unwrap_err();
        assert!(retried.to_string().starts_with(TOO_OLD), "{retried}");
        let updated = app.scheduler.update(app.project.clone(), task.id).await;
        let updated = updated.unwrap_err();
        assert!(updated.to_string().starts_with(TOO_OLD), "{updated}");
        assert_eq!(app.open_store().task(task.id).unwrap(), task);

        fs::remove_file(git).unwrap();
        retry().await.unwrap();
        assert_eq!(app.end(task.id).await.runs, 2);
    }
}
