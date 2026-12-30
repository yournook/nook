//! Projects that many tests begin with, after a run of a task. Nook does it once for a test binary,
//! and each test gets a copy of the files, as if its own daemon had been started again since. So
//! nothing of the run is in the memory of that daemon, and a test of that memory must not begin with
//! a copy.

use std::panic::resume_unwind;

use nook_test_support::TempHome;
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::App;
use crate::records::store::fixture::{assert_closed, move_events};
use crate::system::paths::NookDir;

impl App {
    /// A copy of the project that `begin` makes, in which no task runs anymore. `begins` names it,
    /// with everything that it depends on. No script in its settings can have the home or the
    /// process of the test in it.
    pub(in crate::service::scheduler) async fn copied(
        begins: &[&str],
        begin: impl AsyncFnOnce() -> Self + Send + 'static,
    ) -> Self {
        let begins: Vec<String> = begins.iter().map(|&part| part.to_owned()).collect();
        let copied = spawn_blocking(move || {
            let begins: Vec<&str> = begins.iter().map(String::as_str).collect();
            let (home, original) = TempHome::copy_of(&begins, || files_of(begin));
            let app = Self::at(home);
            let database = app.nook.database(&app.project);
            move_events(&database, &original, app.home.path(), &[]);
            app
        });
        let copied = copied.await;
        copied.unwrap_or_else(|error| resume_unwind(error.into_panic()))
    }
}

/// The home of the project that `begin` makes, once nothing uses it anymore.
fn files_of(begin: impl AsyncFnOnce() -> App) -> TempHome {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let app = runtime.block_on(async {
        let app = begin().await;
        for task in app.open_store().tasks().unwrap() {
            app.until_over(task.id).await;
        }
        app
    });
    // The copies would have a commit that names a home that is gone.
    let commits = app.repo.git(&["log", "--all", "-m", "-p", "--format=%B"]);
    let path = app.home.path().to_str().unwrap();
    assert!(
        !commits.contains(path),
        "a commit names the home: {commits}"
    );

    let App {
        scheduler,
        project,
        home,
        ..
    } = app;
    drop(scheduler);
    // Waits for what still runs on a thread.
    drop(runtime);
    assert_closed(&NookDir::new(home.nook_dir()).database(&project));
    home
}
