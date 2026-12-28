//! Tests of a project whose automatic retries Nook stopped, and of `nook project allow-retries`,
//! through the binary and the daemon. They protect `docs/task-model.md#tasks-that-run-again`.

mod common;

use std::fs;

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_test_support::{TempHome, TestRepo, stderr_of, stdout_of, wait_until, write_executable};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

/// The projects `app` and `other`, whose tasks are retried twice by themselves. The gate of a
/// project fails while the home directory has a file such as `broken-app`, like one that needs a
/// service that is down. Five tasks have a slot at once, because Nook waits some seconds after each
/// retry that failed.
struct Fixture {
    home: TempHome,
    repos: [(&'static str, TestRepo); 2],
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = home.path().join("agent.sh");
        write_executable(&agent, "#!/bin/sh\necho x >> added\n");
        let repos = ["app", "other"].map(|name| {
            let repo = TestRepo::init(home.path().join(name));
            repo.set_user();
            repo.write_nook_toml(&format!(
                "max_parallel = 5\n[pull_request]\nauto = false\n\
                 [[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
                 [[gate]]\nname = \"test\"\ncommand = \"test ! -e '{}'\"\n\
                 [retry]\nmax = 2\nwait = \"1s\"\n",
                agent.display(),
                home.path().join(format!("broken-{name}")).display(),
            ));
            repo.commit("initial commit");
            home.register_project(name, repo.path());
            (name, repo)
        });
        Self { home, repos }
    }

    /// What `nook` with `args` prints in the repository of `project`. It must exit with `code`.
    #[track_caller]
    fn nook(&self, project: &str, args: &[&str], code: i32) -> String {
        let (_, repo) = { self.repos.iter() }
            .find(|(name, _)| *name == project)
            .expect("there is such a project");
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(repo.path()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        stdout_of(&output) + &stderr_of(&output)
    }

    fn breaks(&self, project: &str) {
        let path = self.home.path().join(format!("broken-{project}"));
        fs::write(path, "").expect("the file should be written");
    }

    fn repair(&self, project: &str) {
        let path = self.home.path().join(format!("broken-{project}"));
        fs::remove_file(path).expect("the file should be removed");
    }

    /// What `nook status --json` prints for `project`.
    #[track_caller]
    fn status(&self, project: &str) -> Value {
        let printed = self.nook(project, &["status", "--json"], 0);
        serde_json::from_str(&printed).expect("the output is JSON")
    }

    /// What `nook status --json` prints for `project`, once `is_so` holds for it.
    #[track_caller]
    fn wait_for(&self, project: &str, is_so: impl Fn(&Value) -> bool) -> Value {
        wait_until(LONG, || {
            let status = self.status(project);
            if is_so(&status) {
                Ok(status)
            } else {
                Err(status)
            }
        })
    }

    /// Runs five tasks in `app` while its gate fails, each of which is retried once, and then
    /// task 6, whose retry is held. Returns the status then.
    #[track_caller]
    fn run_until_a_retry_is_held(&self) -> Value {
        self.breaks("app");
        for _ in 1..=5 {
            self.nook("app", &["run", "a prompt"], 0);
        }
        self.wait_for("app", |status| !status["retry_stop"].is_null());
        self.nook("app", &["run", "--wait", "a prompt"], 4);
        let status = self.status("app");
        assert_eq!(states(&status), ["failed"; 6]);
        assert_eq!((retries(&status), held(&status)), (5, vec![6]));
        status
    }

    fn kill_daemon(&self) {
        let pid = pid_in_lock(&self.home).expect("the daemon runs");
        kill_process(pid, Signal::KILL).expect("it is killed");
        wait_until(LONG, || (!is_alive(pid)).then_some(()).ok_or("it is alive"));
    }
}

fn tasks(status: &Value) -> &[Value] {
    status["tasks"].as_array().expect("there is a list")
}

fn states(status: &Value) -> Vec<&str> {
    let named = { tasks(status).iter() }.map(|task| task["state"].as_str());
    named.map(|state| state.expect("a string")).collect()
}

/// The IDs of the tasks whose retry is held.
fn held(status: &Value) -> Vec<u64> {
    { tasks(status).iter() }
        .filter(|task| !task["retry_stop"].is_null())
        .map(|task| task["id"].as_u64().expect("a number"))
        .collect()
}

/// How many automatic retries the tasks had, all together.
fn retries(status: &Value) -> u64 {
    { tasks(status).iter() }
        .map(|task| task["auto_retries"]["had"].as_u64().expect("a number"))
        .sum()
}

#[test]
fn five_failed_retries_stop_those_of_the_project_until_a_person_allows_them() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let status = fixture.run_until_a_retry_is_held();

    assert_eq!(status["stop"], json!(null));
    let stop = status["retry_stop"].clone();
    let last = stop["task"].as_u64().expect("a number");
    assert!((1..=5).contains(&last), "{stop}");
    let says = "the automatic retries of the project are stopped";
    let text = fixture.nook("app", &["status"], 0);
    let why = format!(
        "nook stopped the automatic retries: 5 failed in a row, the last one in task {last}\n\
         stopped "
    );
    assert!(text.starts_with(&why), "{text}");
    let how = " ago, `nook project allow-retries` allows them again\n";
    assert!(text.contains(how), "{text}");
    assert_eq!(text.matches(says).count(), 1, "{text}");
    let details = fixture.nook("app", &["status", "6"], 0);
    let to_do = format!(
        "0 of 2, but {says}, `nook project allow-retries` allows them again, `nook task retry 6` \
         retries only this task"
    );
    assert!(details.contains(&to_do), "{details}");

    // The next daemon knows it too, and starts what a person asks for, but no retry. The other
    // project is retried as before.
    fixture.kill_daemon();
    fixture.repair("app");
    fixture.nook("app", &["run", "--wait", "a prompt"], 0);
    fixture.breaks("other");
    fixture.nook("other", &["run", "--wait", "a prompt"], 4);
    fixture.repair("other");
    let other = fixture.wait_for("other", |status| states(status) == ["passed"]);
    assert_eq!((retries(&other), &other["retry_stop"]), (1, &json!(null)));
    let status = fixture.status("app");
    assert_eq!(status["retry_stop"], stop);
    assert_eq!(states(&status)[..6], ["failed"; 6]);
    assert_eq!(states(&status)[6], "passed");
    assert_eq!((retries(&status), held(&status)), (5, vec![6]));

    // The name works from everywhere.
    let said = fixture.nook("other", &["project", "allow-retries", "app"], 0);

    assert_eq!(
        said,
        "allowed the automatic retries of the project \"app\"\n"
    );
    let status = fixture.wait_for("app", |status| states(status)[5] == "passed");
    assert_eq!(status["retry_stop"], json!(null));
    assert_eq!((retries(&status), held(&status)), (6, vec![]));
    assert!(!fixture.nook("app", &["status"], 0).contains("stopped"));
    // Both stay in the history of the project, see `docs/project-history.md`.
    let history = fixture.nook("other", &["project", "history", "app", "--json"], 0);
    let history: Value = serde_json::from_str(&history).expect("the output is JSON");
    let entries = history["entries"].as_array().expect("there is a list");
    let of_retries = |entry: &Value| (entry["what"].clone(), entry["task"].clone());
    assert_eq!(
        entries.iter().map(of_retries).collect::<Vec<_>>(),
        [
            (json!("retries_stopped"), json!(last)),
            (json!("retries_allowed"), json!(null)),
        ]
    );
}

#[test]
fn a_person_retries_one_task_while_the_automatic_retries_stay_stopped() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let status = fixture.run_until_a_retry_is_held();
    fixture.repair("app");

    // Task 6 would have been retried by itself. That is no automatic retry then.
    for (id, still_held) in [("1", vec![6]), ("6", vec![])] {
        fixture.nook("app", &["task", "retry", id], 0);

        let index = id.parse::<usize>().expect("a number") - 1;
        let after = fixture.wait_for("app", |status| states(status)[index] == "passed");
        assert_eq!(after["retry_stop"], status["retry_stop"]);
        assert_eq!((retries(&after), held(&after)), (5, still_held));
    }
}
