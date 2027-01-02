use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead as _, BufReader, Write as _};
use std::sync::mpsc::{Receiver, channel};

use nook_protocol::open_terminal::OpenTerminals;
use nook_protocol::project::{Project, ProjectName};
use nook_protocol::protocol::samples::group::sample_group;
use nook_protocol::protocol::{
    ErrorCode, ListedProject, Place, ProjectList, Request, Response, SessionInput,
    Snapshot as Tasks,
};
use nook_protocol::pull_request::merger::samples::{sample_merged_by_nook, sample_task_to_merge};
use nook_protocol::task::samples::task;
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_protocol::task_text::{TaskText, TextPiece};
use nook_protocol::terminal::TerminalSize;

use super::*;
use crate::snapshot::{Older, ProjectKey, Scope, TaskKey};

/// Only a test that fails waits so long.
const PATIENCE: Duration = Duration::from_secs(20);

/// Answers as a daemon does, over pairs of sockets.
pub(crate) struct Fake {
    state: Mutex<FakeState>,
}

struct FakeState {
    protocol: u32,
    no_way: Option<NoWay>,
    starts: usize,
    projects: Vec<&'static str>,
    refuses: BTreeSet<&'static str>,
    tasks: Vec<Task>,
    /// The project and the event after which each subscription began.
    subscribed: Vec<(String, Option<u64>)>,
    requests: Vec<Request>,
    /// Each of them once, before the `answer`.
    answers: VecDeque<Response>,
    answer: Option<Response>,
    /// Those that follow the projects, to tell them more.
    watchers: Vec<UnixStream>,
    followers: Vec<UnixStream>,
    streams: Vec<UnixStream>,
    /// The conversations that were opened, and what was typed in each.
    talks: Vec<(UnixStream, Vec<SessionInput>)>,
    /// Nothing that is typed reaches the daemon.
    is_stuck: bool,
    /// Nobody hears that they have caught up.
    holds_back: bool,
    /// Somebody who was away gets everything again.
    forgets: bool,
}

impl Fake {
    pub(crate) fn new(tasks: Vec<Task>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeState {
                protocol: PROTOCOL_VERSION,
                no_way: None,
                starts: 0,
                projects: vec!["app"],
                refuses: BTreeSet::new(),
                tasks,
                subscribed: Vec::new(),
                requests: Vec::new(),
                answers: VecDeque::new(),
                answer: None,
                watchers: Vec::new(),
                followers: Vec::new(),
                streams: Vec::new(),
                talks: Vec::new(),
                is_stuck: false,
                holds_back: false,
                forgets: false,
            }),
        })
    }

    /// To every request but those that follow something.
    pub(crate) fn answer(&self, answer: Response) {
        self.state().answer = Some(answer);
    }

    pub(crate) fn answer_in_turn(&self, answers: impl Into<VecDeque<Response>>) {
        self.state().answers = answers.into();
    }

    pub(crate) fn requests(&self) -> Vec<Request> {
        self.state().requests.clone()
    }

    fn state(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap()
    }

    pub(crate) fn hang_up(&self) {
        for stream in self.state().streams.drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn list_again(&self) {
        let mut state = self.state();
        let list = state.list();
        for watcher in &mut state.watchers {
            send(watcher, &list);
        }
    }

    /// To whoever follows a project.
    fn tell(&self, news: &Response) {
        for follower in &mut self.state().followers {
            send(follower, news);
        }
    }

    /// To the conversation that was opened last.
    pub(crate) fn say(&self, message: &Response) {
        let mut state = self.state();
        send(&mut state.talks.last_mut().unwrap().0, message);
    }

    /// The connections of conversations end, without a word.
    pub(crate) fn cut(&self) {
        for (stream, _) in &self.state().talks {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub(crate) fn be_stuck(&self, is_stuck: bool) {
        self.state().is_stuck = is_stuck;
    }

    /// What the agent printed before comes for a long time.
    pub(crate) fn hold_back(&self) {
        self.state().holds_back = true;
    }

    pub(crate) fn be_unreachable(&self, why: Option<&str>) {
        self.state().no_way = why.map(|why| NoWay::Failed(why.to_owned()));
    }

    /// What was typed in each conversation.
    pub(crate) fn typed(&self) -> Vec<Vec<SessionInput>> {
        let state = self.state();
        state.talks.iter().map(|(_, typed)| typed.clone()).collect()
    }

    /// For those who come back.
    pub(crate) fn go_on_with(&self, tasks: Vec<Task>) {
        let mut state = self.state();
        (state.tasks, state.forgets) = (tasks, true);
    }

    /// Takes over the connection, as the daemon does it.
    fn talk(&self, size: TerminalSize, lines: impl Iterator<Item = String>, stream: &UnixStream) {
        let at = {
            let mut state = self.state();
            let talk = (stream.try_clone().unwrap(), Vec::new());
            state.talks.push(talk);
            state.talks.len() - 1
        };
        send(
            &mut stream.try_clone().unwrap(),
            &Response::SessionResized(size),
        );
        let catches_up = !self.state().holds_back;
        if catches_up {
            send(&mut stream.try_clone().unwrap(), &Response::SessionCaughtUp);
        }
        for line in lines {
            let typed = serde_json::from_str(&line).unwrap();
            self.state().talks[at].1.push(typed);
        }
    }

    fn serve(&self, mut stream: UnixStream) {
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let mut lines = lines.map_while(Result::ok);
        while let Some(line) = lines.next() {
            let request: Request = serde_json::from_str(&line).unwrap();
            let mut state = self.state();
            let answer = match request {
                Request::Hello { protocol } if protocol == state.protocol => Response::Welcome {
                    protocol,
                    version: "0.1.0".to_owned(),
                },
                Request::Hello { protocol } => {
                    let code = ErrorCode::VersionMismatch {
                        daemon_protocol: state.protocol,
                        client_protocol: protocol,
                        active_tasks: 0,
                    };
                    Response::error(code, "another version")
                }
                Request::WatchProjects => {
                    state.watchers.push(stream.try_clone().unwrap());
                    state.list()
                }
                Request::Subscribe { project, after } => {
                    state.subscribed.push((project.to_string(), after));
                    state.followers.push(stream.try_clone().unwrap());
                    let refuses = state.refuses.contains(project.as_str());
                    let news = if refuses {
                        Response::error(ErrorCode::RequestFailed, "its database is broken")
                    } else if after.is_some() && !state.forgets {
                        continue;
                    } else {
                        let tasks = state.tasks.clone();
                        Response::Snapshot(Tasks { seq: 5, tasks })
                    };
                    let news = Box::new(news);
                    Response::Followed { project, news }
                }
                Request::Attach { size, .. }
                | Request::AttachLead { size, .. }
                | Request::AttachTerminal { size, .. }
                    if state.answers.is_empty() && state.answer.is_none() =>
                {
                    state.requests.push(request);
                    drop(state);
                    return self.talk(size, lines, &stream);
                }
                other => {
                    state.requests.push(other);
                    // Without an answer, the connection ends.
                    let next = state.answers.pop_front().or_else(|| state.answer.clone());
                    let Some(answer) = next else {
                        let _ = stream.shutdown(Shutdown::Both);
                        return;
                    };
                    answer
                }
            };
            drop(state);
            send(&mut stream, &answer);
        }
    }
}

impl FakeState {
    fn list(&self) -> Response {
        let projects = self.projects.iter().map(|name| ListedProject {
            project: serde_json::from_value::<Project>(serde_json::json!({
                "name": name, "display_name": name, "git_dir": format!("/home/me/{name}/.git"),
            }))
            .unwrap(),
            label: format!("The {name}"),
        });
        Response::Projects(ProjectList {
            projects: projects.collect(),
            groups: Vec::new(),
            place: Place::Elsewhere,
            home: None,
        })
    }
}

fn send(stream: &mut UnixStream, message: &Response) {
    let mut line = serde_json::to_vec(message).unwrap();
    line.push(b'\n');
    // The app can have gone.
    let _ = stream.write_all(&line);
}

struct Way(Arc<Fake>);

impl Carrier for Way {
    fn has_all(&self) -> bool {
        !self.0.state().is_stuck
    }
}

impl Open for Way {
    fn open_carried(&self) -> Result<(UnixStream, Option<Arc<dyn Carrier>>), NoWay> {
        let carrier = Arc::new(Self(Arc::clone(&self.0)));
        Ok((self.open()?, Some(carrier)))
    }

    fn open(&self) -> Result<UnixStream, NoWay> {
        let mut state = self.0.state();
        match &state.no_way {
            Some(NoWay::NotRunning) => return Err(NoWay::NotRunning),
            Some(NoWay::Failed(why)) => return Err(NoWay::Failed(why.clone())),
            Some(NoWay::Refused(why)) => return Err(NoWay::Refused(why.clone())),
            None => {}
        }
        let (app, daemon) = UnixStream::pair().unwrap();
        state.streams.push(daemon.try_clone().unwrap());
        drop(state);
        let fake = Arc::clone(&self.0);
        thread::spawn(move || fake.serve(daemon));
        Ok(app)
    }

    fn start(&self) -> Result<(), NoWay> {
        let mut state = self.0.state();
        state.starts += 1;
        state.no_way = None;
        Ok(())
    }
}

pub(crate) struct Followed {
    pub(crate) machine: Arc<Machine>,
    changed: Receiver<()>,
}

impl Followed {
    pub(crate) fn new(fake: &Arc<Fake>) -> Self {
        let (tell, changed) = channel();
        let tell = move || {
            let _ = tell.send(());
        };
        let way = Arc::new(Way(Arc::clone(fake)));
        let id = MachineId::this_computer();
        let machine = Machine::follow(id, "My Mac", way, Follow::default(), tell);
        let machine = Arc::new(machine);
        Self { machine, changed }
    }

    pub(crate) fn until(&self, is_so: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let snapshot = self.machine.snapshot();
            if is_so(&snapshot) {
                return snapshot;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let heard = self.changed.recv_timeout(left);
            heard.unwrap_or_else(|_| panic!("it does not come: {snapshot:?}"));
        }
    }

    pub(crate) fn with_tasks(&self) -> Arc<Snapshot> {
        self.until(|it| it.link.is_online() && it.projects.iter().all(|it| it.live.is_some()))
    }
}

fn app() -> ProjectKey {
    ProjectKey {
        machine: MachineId::this_computer(),
        project: "app".parse::<ProjectName>().unwrap(),
    }
}

pub(crate) fn first() -> TaskKey {
    app().task(TaskId::new(1).unwrap())
}

#[test]
fn the_projects_and_their_tasks_come_by_themselves() {
    let fake = Fake::new(vec![task(TaskState::NeedsReview)]);
    let followed = Followed::new(&fake);

    let snapshot = followed.with_tasks();

    assert_eq!(snapshot.projects[0].label, "The app");
    assert_eq!(snapshot.needs_you(), 1);
    assert_eq!(snapshot.waiting(), [first()]);
    assert_eq!(snapshot.link.says(), None);
}

#[test]
fn closed_tasks_say_whose_they_are() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let mut snapshot = followed.with_tasks().as_ref().clone();
    let group = sample_group();
    snapshot.groups = vec![group.clone()];
    let title = |scope| snapshot.closed_title(&scope);
    assert_eq!(
        title(Scope::Project(app().project)),
        "Closed tasks of The app"
    );
    let of_group = format!("Closed tasks of {}", group.name);
    assert_eq!(title(Scope::Group(group.id)), of_group);
    assert_eq!(title(Scope::All), "Closed tasks");
}

#[test]
fn a_daemon_that_never_tells_of_terminals_cannot_open_one() {
    let fake = Fake::new(vec![task(TaskState::NeedsReview)]);
    let followed = Followed::new(&fake);
    assert!(!followed.with_tasks().projects[0].knows_terminals);

    fake.tell(&Response::Followed {
        project: app().project,
        news: Box::new(Response::OpenTerminals(OpenTerminals::default())),
    });
    followed.until(|it| it.projects[0].knows_terminals);
}

#[test]
fn what_was_known_stays_and_goes_on_after_the_last_event() {
    let fake = Fake::new(vec![task(TaskState::NeedsReview)]);
    let followed = Followed::new(&fake);
    followed.with_tasks();

    fake.state().no_way = Some(NoWay::Failed("no route to host".to_owned()));
    fake.hang_up();
    let snapshot =
        followed.until(|it| matches!(&it.link, Link::Offline { why } if why.contains("route")));
    assert_eq!(snapshot.waiting(), [first()]);
    let says = snapshot.link.says().unwrap();
    assert_eq!(says, "No connection, trying again: no route to host.");

    fake.state().no_way = None;
    followed.until(|it| it.link.is_online());
    // To ask for everything again would show an empty board in between.
    wait_for(|| fake.state().subscribed.len() == 2);
    let subscribed = fake.state().subscribed.clone();
    assert_eq!(
        subscribed,
        [("app".to_owned(), None), ("app".to_owned(), Some(5))]
    );
}

/// The tasks in the snapshot of an app that begins with them.
fn with(task: Task) -> Arc<Snapshot> {
    Followed::new(&Fake::new(vec![task])).with_tasks()
}

#[test]
fn only_what_nook_merged_itself_while_the_app_looked_is_new() {
    let open = with(sample_task_to_merge([]));
    let by_nook = with(sample_task_to_merge(sample_merged_by_nook()));
    let [_, seen, closed] = sample_merged_by_nook();
    let by_person = with(sample_task_to_merge([seen.clone(), closed]));
    assert_eq!(by_nook.merged_since(&open), [first()]);
    assert_eq!(by_nook.merged_since(&by_nook), []);
    assert_eq!(by_person.merged_since(&open), []);
    // GitHub has merged it, and nook has not closed the task yet.
    let [started, ..] = sample_merged_by_nook();
    let not_closed = with(sample_task_to_merge([started, seen]));
    assert_eq!(not_closed.merged_since(&open), []);
    assert_eq!(by_nook.merged_since(&not_closed), [first()]);
    let before = with(task(TaskState::Queued));
    assert_eq!(open.merged_since(&before), []);
}

/// For what the app does not hear of.
pub(crate) fn wait_for(is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < PATIENCE, "it should happen");
        thread::yield_now();
    }
}

#[test]
fn a_project_comes_and_goes_with_the_list() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    followed.with_tasks();

    fake.state().projects = vec!["web", "app"];
    fake.list_again();
    followed.until(|it| it.projects.len() == 2 && it.projects[0].live.is_some());

    fake.state().projects = vec!["web"];
    fake.list_again();
    let snapshot = followed.until(|it| it.projects.len() == 1);
    assert_eq!(snapshot.projects[0].key.project.as_str(), "web");
}

#[test]
fn a_refused_project_says_why_and_is_asked_for_again() {
    let fake = Fake::new(Vec::new());
    fake.state().refuses.insert("app");
    let followed = Followed::new(&fake);

    let snapshot = followed.until(|it| it.projects.iter().any(|it| it.refused.is_some()));
    let why = snapshot.projects[0].refused.as_deref();
    assert_eq!(why, Some("its database is broken"));

    fake.state().refuses.clear();
    let snapshot = followed.with_tasks();
    assert_eq!(snapshot.projects[0].refused, None);
}

#[test]
fn another_version_says_what_to_update() {
    for (protocol, older, says) in [
        (
            PROTOCOL_VERSION + 1,
            Older::App,
            "nook on this computer is newer than this app. Update the app.",
        ),
        (
            PROTOCOL_VERSION - 1,
            Older::Nook,
            "nook on this computer is older than this app. Run `nook self update` there.",
        ),
    ] {
        let fake = Fake::new(Vec::new());
        fake.state().protocol = protocol;
        let followed = Followed::new(&fake);
        let snapshot = followed.until(|it| matches!(it.link, Link::OtherVersion { .. }));
        let says = says.to_owned();
        assert_eq!(snapshot.link, Link::OtherVersion { older, says });
    }
}

#[test]
fn a_daemon_is_started_once_and_then_only_for_a_person() {
    let fake = Fake::new(Vec::new());
    fake.state().no_way = Some(NoWay::NotRunning);
    let followed = Followed::new(&fake);
    followed.until(|it| it.link.is_online());
    assert_eq!(fake.state().starts, 1);

    fake.state().no_way = Some(NoWay::NotRunning);
    fake.hang_up();
    followed.until(|it| it.link == Link::NotRunning);
    assert_eq!(fake.state().starts, 1);

    followed.machine.connect_again();
    followed.until(|it| it.link.is_online());
    assert_eq!(fake.state().starts, 2);
}

#[test]
fn a_request_is_sent_once_also_if_its_answer_gets_lost() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);

    let failure = followed.machine.drop_task(&first(), 1, "").unwrap_err();

    assert!(!failure.is_refusal());
    assert!(failure.says().contains("check what was done"), "{failure}");
    assert_eq!(fake.requests().len(), 1);
}

#[test]
fn a_refusal_is_told_from_a_lost_answer() {
    let fake = Fake::new(Vec::new());
    fake.answer(Response::error(ErrorCode::RequestFailed, "no task 1"));
    let followed = Followed::new(&fake);

    let failure = followed.machine.drop_task(&first(), 1, "").unwrap_err();

    assert!(failure.is_refusal());
    assert!(failure.says().ends_with("o task 1"), "{failure}");
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
/// The terminal can show a conversation that the tasks do not have yet.
#[test]
fn the_end_of_a_conversation_names_its_run_once_that_is_known() {
    let talks = Task {
        runs: 3,
        interactive: true,
        ..task(TaskState::Preparing)
    };
    let ended = Task {
        runs: 2,
        ..task(TaskState::Failed)
    };
    for (now, run) in [(talks, Some(3)), (ended, None)] {
        let fake = Fake::new(vec![now]);
        let followed = Followed::new(&fake);
        followed.with_tasks();
        fake.answer(Response::FinishRequested);

        followed.machine.finish_conversation(&first()).unwrap();

        let expected = Request::FinishSession {
            project: app().project,
            task: first().task,
            run,
        };
        assert_eq!(fake.requests(), [expected]);
    }
}

#[test]
fn several_files_are_read_one_after_the_other_and_shown_as_one_patch() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let paths = ["a.rs".to_owned(), "b.rs".to_owned()];
    let patch = |path: &String| {
        let bytes = format!("diff --git a/{path} b/{path}\n@@ -1 +1 @@\n-old\n+new\n").into();
        Response::TaskText(TextPiece {
            restarts: false,
            bytes,
            is_last: true,
        })
    };
    fake.answer_in_turn(paths.each_ref().map(patch));

    let patch = followed.machine.files(&first(), &paths).unwrap();

    let shown: Vec<_> = patch.files.into_iter().map(|file| file.path).collect();
    assert_eq!(shown, paths);
    let asked = fake.requests().into_iter().map(|request| match request {
        Request::ReadText {
            text: TaskText::File { path },
            ..
        } => path,
        other => panic!("{other:?}"),
    });
    assert_eq!(asked.collect::<Vec<_>>(), paths);
}
