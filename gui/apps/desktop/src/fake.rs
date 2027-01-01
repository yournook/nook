//! A daemon with two tasks that need a review, as far as the screens ask it.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use nook_app_model::nook_protocol::cause::{Action, ActionKind, NeedsYou};
use nook_app_model::nook_protocol::protocol::samples::status::all;
use nook_app_model::nook_protocol::protocol::{
    ErrorCode, ListedProject, PROTOCOL_VERSION, Place, ProjectList, Request, Response, Snapshot,
};
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::nook_protocol::task::samples::task;
use nook_app_model::nook_protocol::task::{Task, TaskId, TaskState};
use nook_app_model::nook_protocol::task_text::{TaskText, TextPiece};
use nook_app_model::{MachineId, NoWay, Open, ProjectKey, TaskKey};
use tempfile::TempDir;

use crate::nook::Nook;
use crate::shell::Shell;

pub struct State {
    pub run: u32,
    /// The only line that the task added.
    pub added: &'static str,
    /// What is asked and begins with this is answered later.
    pub holds: Option<&'static str>,
    /// What is asked about a task is refused.
    pub fails: bool,
    /// Whatever was asked about a task, such as `details 1`.
    pub asked: Vec<String>,
    news: u64,
    followers: Vec<UnixStream>,
}

#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>);

pub fn key(task: u64) -> TaskKey {
    let project = ProjectKey {
        machine: MachineId::this_computer(),
        project: "app".parse().unwrap(),
    };
    project.task(TaskId::new(task).unwrap())
}

fn needs_review(id: TaskId, run: u32) -> (Task, TaskDetails) {
    let mut samples = all().responses.into_iter();
    let details = samples.find_map(|response| match response {
        Response::TaskDetails(details) => Some(*details),
        _ => None,
    });
    let mut details = details.unwrap();
    let mut now = task(TaskState::NeedsReview);
    (now.id, now.runs, now.state_event) = (id, run, u64::from(run));
    now.commit.clone_from(&details.commit);
    (details.runs, details.task.id) = (run, id);
    details.task.state = TaskState::NeedsReview;
    let action = |kind| Action {
        kind,
        command: None,
        does: "Does it".to_owned(),
        goes_on: true,
    };
    details.task.needs_you = Some(Box::new(NeedsYou {
        causes: now.causes(),
        actions: vec![action(ActionKind::Approve), action(ActionKind::Reject)],
    }));
    (now, details)
}

fn send(stream: &mut UnixStream, response: &Response) {
    let mut line = serde_json::to_vec(response).unwrap();
    line.push(b'\n');
    // The app can be gone.
    let _ = stream.write_all(&line);
}

impl Fake {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(State {
            run: 2,
            added: "old",
            holds: None,
            fails: false,
            asked: Vec::new(),
            news: 0,
            followers: Vec::new(),
        })))
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// How often this was asked.
    pub fn count(&self, asked: &str) -> usize {
        let state = self.state();
        state.asked.iter().filter(|it| *it == asked).count()
    }

    /// Changes the tasks, and tells those who follow them.
    pub fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state());
        let news = self.tasks();
        for follower in &mut self.state().followers {
            send(follower, &news);
        }
    }

    fn tasks(&self) -> Response {
        let mut state = self.state();
        state.news += 1;
        let tasks = [1, 2].map(|id| needs_review(TaskId::new(id).unwrap(), state.run).0);
        let snapshot = Snapshot {
            seq: state.news,
            tasks: tasks.into(),
        };
        Response::Followed {
            project: "app".parse().unwrap(),
            news: Box::new(Response::Snapshot(snapshot)),
        }
    }

    fn about_task(&self, asked: &str, answer: impl FnOnce(&State) -> Response) -> Response {
        self.state().asked.push(asked.to_owned());
        let is_held = |state: &State| state.holds.is_some_and(|held| asked.starts_with(held));
        while is_held(&self.state()) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let state = self.state();
        if state.fails {
            return Response::error(ErrorCode::RequestFailed, "the disk is full");
        }
        answer(&state)
    }

    fn answer(&self, request: Request) -> Option<Response> {
        Some(match request {
            // The app asks with an old one first, to learn the version.
            Request::Hello { protocol } if protocol != PROTOCOL_VERSION => Response::error(
                ErrorCode::VersionMismatch {
                    daemon_protocol: PROTOCOL_VERSION,
                    client_protocol: protocol,
                    active_tasks: 0,
                },
                "another version",
            ),
            Request::Hello { protocol } => Response::Welcome {
                protocol,
                version: "0.1.0".into(),
            },
            Request::WatchProjects => {
                let project = r#"{"name":"app","display_name":"app","git_dir":"/app/.git"}"#;
                Response::Projects(ProjectList {
                    projects: vec![ListedProject {
                        project: serde_json::from_str(project).unwrap(),
                        label: "App".into(),
                    }],
                    groups: Vec::new(),
                    place: Place::Elsewhere,
                    home: None,
                })
            }
            Request::ShowTask { task, .. } => self
                .about_task(&format!("details {task}"), |state| {
                    Response::TaskDetails(Box::new(needs_review(task, state.run).1))
                }),
            Request::ReadText { text, .. } => {
                let (name, is_log) = match text {
                    TaskText::Log { .. } => ("log", true),
                    _ => ("text", false),
                };
                self.about_task(name, |state| {
                    let added = state.added;
                    let diff = format!(
                        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n\
                         +++ b/src/lib.rs\n@@ -1 +1 @@\n-removed\n+{added}\n"
                    );
                    Response::TaskText(TextPiece {
                        restarts: false,
                        bytes: if is_log { Vec::new() } else { diff.into() },
                        is_last: true,
                    })
                })
            }
            Request::DecideTask { task, .. } => {
                self.about_task(&format!("decide {task}"), |state| Response::TaskDecided {
                    task: Box::new(needs_review(task, state.run).1.task),
                    is_pushed: false,
                })
            }
            _ => return None,
        })
    }

    fn serve(&self, mut stream: UnixStream) {
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        for line in lines.map_while(Result::ok) {
            let request = serde_json::from_str(&line).unwrap();
            if matches!(request, Request::Subscribe { .. }) {
                let follower = stream.try_clone().unwrap();
                self.state().followers.push(follower);
                send(&mut stream, &self.tasks());
            } else if !matches!(request, Request::WatchUsage) {
                let Some(answer) = self.answer(request) else {
                    return;
                };
                send(&mut stream, &answer);
            }
        }
    }
}

impl Open for Fake {
    fn open(&self) -> Result<UnixStream, NoWay> {
        let (app, daemon) = UnixStream::pair().unwrap();
        let fake = self.clone();
        std::thread::spawn(move || fake.serve(daemon));
        Ok(app)
    }
}

/// Waits for what comes from another thread.
pub fn until(cx: &mut VisualTestContext, is: impl Fn(&mut VisualTestContext) -> bool) {
    for _ in 0..4000 {
        cx.run_until_parked();
        if is(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("it did not happen");
}

/// Its window is in front, and it knows the tasks. The files are in the directory.
pub fn window<'a>(
    fake: &Fake,
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, TempDir, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let files = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        crate::set_up(cx);
        Nook::start_with(Arc::new(fake.clone()), files.path(), cx);
    });
    let (shell, cx) = cx.add_window_view(Shell::new);
    cx.update(|window, _| window.activate_window());
    let knows = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| Nook::read(cx).snapshot().task(&key(2)).is_some())
    };
    until(cx, knows);
    (shell, files, cx)
}
