//! A daemon with two projects, in each of which two tasks need a review, as far as the screens ask
//! it.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use nook_app_model::nook_protocol::activity::Activity;
use nook_app_model::nook_protocol::cause::{Action, ActionKind, NeedsYou};
use nook_app_model::nook_protocol::decision::event::Verdict;
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::line_note::{LineNote, LinePlace};
use nook_app_model::nook_protocol::project::ProjectName;
use nook_app_model::nook_protocol::protocol::samples::features;
use nook_app_model::nook_protocol::protocol::samples::status::all;
use nook_app_model::nook_protocol::protocol::{
    ErrorCode, ListedProject, PROTOCOL_VERSION, Place, ProjectGroup, ProjectList, Request,
    Response, Snapshot,
};
use nook_app_model::nook_protocol::pull_request::event::samples::{
    sample_pull_request, sample_status,
};
use nook_app_model::nook_protocol::pull_request::{
    MergeMethod, MergeQueue, Mergeability, PullRequestStatus, Rules,
};
use nook_app_model::nook_protocol::reason::ReasonId;
use nook_app_model::nook_protocol::requests::{AskedBy, AskedPart};
use nook_app_model::nook_protocol::scheduler::Work;
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::nook_protocol::task::samples::task;
use nook_app_model::nook_protocol::task::{Task, TaskId, TaskState};
use nook_app_model::nook_protocol::task_text::{TaskText, TextPiece};
use nook_app_model::{MachineId, NoWay, Open, ProjectKey, TaskKey};
use tempfile::TempDir;

use crate::nook::Nook;
use crate::open_at::OpenAt;
use crate::shell::Shell;
use crate::updates;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tells {
    AtOnce,
    WithTheNext,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Daemon {
    Runs,
    /// Until somebody starts it.
    Ended,
}

pub struct State {
    pub run: u32,
    pub titles: [&'static str; 2],
    /// How many tasks the first project has besides.
    pub more: usize,
    /// Of every task that was not decided about.
    pub phase: TaskState,
    /// What every task that passed is like.
    pub passed: Option<Box<Task>>,
    /// The agents wait for an answer.
    pub waits: bool,
    /// The texts of the tasks that were created in the first project.
    pub created: Vec<String>,
    /// It stops before it answers that a task is created, and does not come back.
    pub stops: bool,
    /// The only line that the task added.
    pub added: &'static str,
    /// What is asked and begins with this is answered later.
    pub holds: Option<&'static str>,
    /// Whether those who follow the tasks hear of a change.
    pub tells: Tells,
    /// What a step printed.
    pub log: &'static str,
    pub groups: Vec<ProjectGroup>,
    /// What is asked about a task is refused.
    pub fails: bool,
    daemon: Daemon,
    pub starts: usize,
    /// Whatever was asked about a task, such as `details 1`.
    pub asked: Vec<String>,
    news: u64,
    pub notes: HashMap<(ProjectName, TaskId), Vec<LineNote>>,
    /// Of one run each.
    seen: HashMap<(ProjectName, TaskId, u32), Vec<ReasonId>>,
    pub decided: HashMap<(ProjectName, TaskId), TaskState>,
    followers: Vec<(ProjectName, UnixStream)>,
    /// Those who follow which projects and groups there are.
    watchers: Vec<UnixStream>,
}

#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>);

pub fn key(task: u64) -> TaskKey {
    key_in("app", task)
}

pub fn key_in(project: &str, task: u64) -> TaskKey {
    let project = ProjectKey {
        machine: MachineId::this_computer(),
        project: project.parse().unwrap(),
    };
    project.task(TaskId::new(task).unwrap())
}

/// Which GitHub would merge.
fn with_pull_request(task: &mut Task) {
    let pull_request = sample_pull_request();
    task.commit = Some(pull_request.commit.clone());
    task.pull_request = Some(pull_request);
    task.pull_request_status = Some(PullRequestStatus {
        mergeability: Mergeability::Clean,
        checks: Vec::new(),
        reviews: Vec::new(),
        comments: Vec::new(),
        is_draft: false,
        rules: Rules::Met,
        merge_queue: MergeQueue::NoQueue,
        ..sample_status()
    });
}

fn task_of(id: TaskId, state: &State, phase: TaskState) -> (Task, TaskDetails) {
    let mut samples = all().responses.into_iter();
    let details = samples.find_map(|response| match response {
        Response::TaskDetails(details) => Some(*details),
        _ => None,
    });
    let mut details = details.unwrap();
    let mut now = task(phase);
    let run = state.run;
    (now.id, now.runs) = (id, run);
    // A decision is an event too.
    now.state_event = 2 * u64::from(run) + u64::from(phase != TaskState::NeedsReview);
    now.interactive = state.waits;
    now.activity = state.waits.then_some(Activity {
        last_output: None,
        last_operation: None,
        waits_for_user: true,
    });
    now.commit.clone_from(&details.commit);
    (details.runs, details.task.id) = (run, id);
    details.task.state = phase;
    if phase == TaskState::Passed {
        with_pull_request(&mut now);
        if let Some(passed) = &state.passed {
            now.merging.clone_from(&passed.merging);
            now.pull_request_status
                .clone_from(&passed.pull_request_status);
        }
    }
    let action = |kind| Action {
        kind,
        command: None,
        does: "Does it".to_owned(),
        goes_on: true,
    };
    details.task.needs_you = Some(Box::new(NeedsYou {
        causes: now.causes(),
        actions: if state.waits {
            vec![action(ActionKind::Attach)]
        } else {
            vec![action(ActionKind::Approve), action(ActionKind::Reject)]
        },
    }));
    (now, details)
}

fn asked((text, _): (&String, u64)) -> AskedPart {
    AskedPart {
        text: text.clone(),
        by: AskedBy::User,
        run: None,
    }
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
            titles: ["one", "two"],
            more: 0,
            phase: TaskState::NeedsReview,
            passed: None,
            waits: false,
            created: Vec::new(),
            stops: false,
            added: "old",
            holds: None,
            tells: Tells::AtOnce,
            log: "",
            groups: Vec::new(),
            fails: false,
            daemon: Daemon::Runs,
            starts: 0,
            asked: Vec::new(),
            news: 0,
            notes: HashMap::new(),
            seen: HashMap::new(),
            decided: HashMap::new(),
            followers: Vec::new(),
            watchers: Vec::new(),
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
        if self.state().tells == Tells::WithTheNext {
            return;
        }
        let news = ["app", "web"].map(|project| self.tasks(&project.parse().unwrap()));
        for (project, follower) in &mut self.state().followers {
            let of = |news: &&Response| matches!(news, Response::Followed { project: of, .. } if of == project);
            send(follower, news.iter().find(of).unwrap());
        }
    }

    /// Ends like a daemon that is stopped.
    pub fn leave(&self) {
        let mut state = self.state();
        state.daemon = Daemon::Ended;
        let followers = std::mem::take(&mut state.followers);
        let followers = followers.into_iter().map(|(_, stream)| stream);
        for stream in followers.chain(std::mem::take(&mut state.watchers)) {
            // The app can be gone.
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Also for those who come over a socket in the file system.
    pub fn listen(&self, socket: &Path) {
        let listener = UnixListener::bind(socket).unwrap();
        let fake = self.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (fake, stream) = (fake.clone(), stream.unwrap());
                std::thread::spawn(move || fake.serve(stream));
            }
        });
    }

    /// Changes the groups, and tells those who follow them.
    pub fn regroup(&self, groups: Vec<ProjectGroup>) {
        self.state().groups = groups;
        let news = self.projects();
        for watcher in &mut self.state().watchers {
            send(watcher, &news);
        }
    }

    fn projects(&self) -> Response {
        let project = r#"{"name":"app","display_name":"app","git_dir":"/app/.git"}"#;
        Response::Projects(ProjectList {
            projects: vec![
                ListedProject {
                    project: serde_json::from_str(project).unwrap(),
                    label: "App".into(),
                },
                ListedProject {
                    project: serde_json::from_str(&project.replace("app", "web")).unwrap(),
                    label: "Web".into(),
                },
            ],
            groups: self.state().groups.clone(),
            place: Place::Elsewhere,
            home: None,
        })
    }

    fn tasks(&self, project: &ProjectName) -> Response {
        let mut state = self.state();
        state.news += 1;
        let mut tasks = Vec::from([1, 2].map(|id| {
            let id = TaskId::new(id).unwrap();
            let decided = state.decided.get(&(project.clone(), id)).copied();
            let now = decided.unwrap_or(state.phase);
            let (mut task, _) = task_of(id, &state, now);
            let notes = state.notes.get(&(project.clone(), id));
            task.line_notes = notes.cloned().unwrap_or_default();
            let seen = state.seen.get(&(project.clone(), id, state.run));
            task.seen_reasons = seen.cloned().unwrap_or_default();
            task.prompt = Some(state.titles[usize::from(id.get() == 2)].to_owned());
            task
        }));
        if project.as_str() == "app" {
            tasks.extend(
                (100..)
                    .take(state.more)
                    .map(|id| task_of(TaskId::new(id).unwrap(), &state, state.phase).0),
            );
            tasks.extend(state.created.iter().zip(7..).map(|(text, id)| {
                let (mut task, _) = task_of(TaskId::new(id).unwrap(), &state, TaskState::Queued);
                task.prompt = Some(text.clone());
                task
            }));
        }
        let snapshot = Snapshot {
            seq: state.news,
            tasks,
        };
        Response::Followed {
            project: project.clone(),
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

    fn note_line(&self, of: (ProjectName, TaskId), place: LinePlace, text: String) {
        self.change(|state| {
            let note = LineNote {
                number: state.news,
                place,
                code: state.added.to_owned(),
                commit: "c0de".to_owned(),
                run: state.run,
                text,
                is_settled: false,
                is_gone: false,
            };
            let notes = state.notes.entry(of).or_default();
            notes.retain(|it| it.place != note.place);
            if !note.text.is_empty() {
                notes.push(note);
            }
        });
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
            Request::ListTasks { project } => {
                let is_stopped = { self.state().stops } && self.count("run") > 0;
                if is_stopped {
                    return None;
                }
                let Response::Followed { news, .. } = self.tasks(&project) else {
                    return None;
                };
                let Response::Snapshot(snapshot) = *news else {
                    return None;
                };
                let state = self.state();
                let report = |task: Task| task_of(task.id, &state, task.state).1.task;
                Response::Tasks {
                    tasks: snapshot.tasks.into_iter().map(report).collect(),
                    next: None,
                    issues: None,
                    stop: None,
                    hints: Vec::new(),
                }
            }
            Request::ShowTask { task, .. } => {
                self.about_task(&format!("details {task}"), |state| {
                    let mut details = task_of(task, state, state.phase).1;
                    let created = state
                        .created
                        .iter()
                        .zip(7..)
                        .find(|(_, id)| *id == task.get());
                    details.asked = created.map(asked).into_iter().collect();
                    Response::TaskDetails(Box::new(details))
                })
            }
            Request::ReadText {
                text: TaskText::Log { from, .. },
                ..
            } => {
                // As it is when it is asked for, also if the answer comes later.
                let log = self.state().log.as_bytes();
                let bytes = log[usize::try_from(from).unwrap()..].to_vec();
                self.about_task("log", |_| {
                    Response::TaskText(TextPiece {
                        restarts: false,
                        bytes,
                        is_last: true,
                    })
                })
            }
            Request::ReadText { .. } => self.about_task("text", |state| {
                let added = state.added;
                let diff = format!(
                    "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n\
                         +++ b/src/lib.rs\n@@ -1 +1 @@\n-removed\n+{added}\n"
                );
                Response::TaskText(TextPiece {
                    restarts: false,
                    bytes: diff.into(),
                    is_last: true,
                })
            }),
            Request::Run(new) if self.state().stops => {
                let Work::Prompt(text) = new.work else {
                    return None;
                };
                self.state().asked.push("run".to_owned());
                self.change(|state| state.created.push(text));
                return None;
            }
            Request::Run(_) => self.about_task("run", |state| {
                Response::Task(task_of(TaskId::new(7).unwrap(), state, state.phase).1.task)
            }),
            Request::NoteLine {
                project,
                task,
                place,
                text,
                ..
            } => {
                let answer = self.about_task("note", |state| {
                    Response::Task(task_of(task, state, state.phase).1.task)
                });
                if matches!(answer, Response::Task(_)) {
                    self.note_line((project, task), place, text);
                }
                answer
            }
            Request::SettleNote {
                project,
                task,
                number,
                settled,
            } => {
                let answer = self.about_task("settle", |state| {
                    Response::Task(task_of(task, state, state.phase).1.task)
                });
                self.change(|state| {
                    let notes = state.notes.entry((project, task)).or_default();
                    for note in notes.iter_mut().filter(|it| it.number == number) {
                        note.is_settled = settled;
                    }
                });
                answer
            }
            // No test waits for it, or counts it.
            Request::SeeReasons {
                project,
                task,
                run,
                reasons,
            } => {
                self.change(|state| {
                    let of = (project, task, run.unwrap_or(state.run));
                    state.seen.entry(of).or_default().extend(reasons);
                });
                let state = self.state();
                Response::Task(task_of(task, &state, state.phase).1.task)
            }
            Request::PlanMerge { .. } => {
                let samples = features().into_iter().flat_map(|(_, it)| it.responses);
                { samples }.find(|it| matches!(it, Response::MergePlan(_)))?
            }
            Request::MergePullRequest { method, .. } => {
                let method = method.map_or("", MergeMethod::as_str);
                self.about_task(&format!("merge {method}"), |_| {
                    Response::error(ErrorCode::RequestFailed, "GitHub is not there")
                })
            }
            Request::StartLead { of } => {
                let name = serde_json::to_string(&of).unwrap();
                let mut state = self.state();
                state.asked.push(format!("start lead {name}"));
                let group = { state.groups.iter() }.find(|it| LeadOf::Group(it.id.clone()) == of);
                Response::LeadStarted {
                    projects: group.map_or_else(Vec::new, |group| group.projects.clone()),
                }
            }
            Request::AttachLead { size, .. } => Response::SessionResized(size),
            Request::ClearLead { of } => {
                let of = serde_json::to_string(&of).unwrap();
                self.state().asked.push(format!("clear lead {of}"));
                Response::LeadCleared { was_there: true }
            }
            Request::DecideTask {
                project,
                task,
                verdict,
                ..
            } => {
                let after = match verdict {
                    Verdict::Approved { .. } => TaskState::Passed,
                    // Its agent goes on.
                    Verdict::Rejected { .. } => TaskState::Running,
                };
                let of = if project.as_str() == "app" {
                    String::new()
                } else {
                    format!("{project} ")
                };
                let answer = self.about_task(&format!("decide {of}{task}"), |state| {
                    Response::TaskDecided {
                        task: Box::new(task_of(task, state, after).1.task),
                        is_pushed: false,
                    }
                });
                if matches!(answer, Response::TaskDecided { .. }) {
                    self.change(|state| {
                        state.decided.insert((project, task), after);
                    });
                }
                answer
            }
            _ => return None,
        })
    }

    fn serve(&self, mut stream: UnixStream) {
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        for line in lines.map_while(Result::ok) {
            let request = serde_json::from_str(&line).unwrap();
            if let Request::Subscribe { project, .. } = request {
                let follower = stream.try_clone().unwrap();
                self.state().followers.push((project.clone(), follower));
                send(&mut stream, &self.tasks(&project));
            } else if matches!(request, Request::WatchProjects) {
                let watcher = stream.try_clone().unwrap();
                self.state().watchers.push(watcher);
                send(&mut stream, &self.projects());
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
        if self.state().daemon == Daemon::Ended {
            return Err(NoWay::NotRunning);
        }
        let (app, daemon) = UnixStream::pair().unwrap();
        let fake = self.clone();
        std::thread::spawn(move || fake.serve(daemon));
        Ok(app)
    }

    fn start(&self) -> Result<(), NoWay> {
        let mut state = self.state();
        state.starts += 1;
        state.daemon = Daemon::Runs;
        Ok(())
    }
}

/// Waits for what comes from another thread.
#[track_caller]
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

/// As [`window`], after the app has started again from there.
pub fn window_at<'a>(
    fake: &Fake,
    from: OpenAt,
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, TempDir, &'a mut VisualTestContext) {
    cx.update(|cx| cx.set_global(from));
    window(fake, cx)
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
        updates::start_with(None, cx);
    });
    let (shell, cx) = cx.add_window_view(Shell::new);
    cx.update(|window, _| window.activate_window());
    let knows = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let snapshot = Nook::read(cx).snapshot();
            [key(2), key_in("web", 2)]
                .iter()
                .all(|key| snapshot.task(key).is_some())
        })
    };
    until(cx, knows);
    (shell, files, cx)
}
