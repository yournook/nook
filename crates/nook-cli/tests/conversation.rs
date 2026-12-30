//! Tests of conversations about a task that has stopped, through the daemon and its
//! protocol, with a fake agent on a terminal.

mod common;

use std::fs;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use common::{LONG, StopDaemon, project, task_id};
use nook_client::{Attempt, Connection};
use nook_core::records::note::FORM;
use nook_core::records::status::TaskDetails;
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskState};
use nook_core::run::terminal::TerminalSize;
use nook_core::service::protocol::{Request, Response};
use nook_core::service::subscription::LiveTasks;
use nook_core::system::paths::NookDir;
use nook_protocol::event::{CheckOutcome, SignalKind, Verdict};
use nook_test_support::{
    TempHome, TestRepo, git, keep_printing, wait_until, wait_until_exists, write_executable,
};

/// What the agent runs. Alone, it runs the first line of what it is asked now as a shell
/// script, because nook adds more lines. In a conversation, it records what it was told
/// and which commits it found, and runs the line that the user types. If there is a record
/// `works`, it first moves its screen for a few seconds.
const AGENT: &str = r#"
if [ "$1" = work ]; then
    now="${2##*What the user asks for now}"
    eval "$(printf '%s\n' "$now" | grep . | head -n 1)"
    exit
fi
git log --format=%s > "$records/commits-$NOOK_TASK_ID"
printf '%s' "$2" > "$records/part-$NOOK_TASK_ID"
mv "$records/part-$NOOK_TASK_ID" "$records/told-$NOOK_TASK_ID"
if [ -e "$records/works" ]; then
    {move_the_screen}
    printf 'May I?'
fi
read -r line
eval "$line"
"#;

/// A gate that passes if the file `code` says `good`.
const GOOD: &str = "[[gate]]\nname = \"test\"\ncommand = \"grep -qx good code\"\n";

/// Makes the gate pass, with a commit of the agent itself.
const WORKS: &str = "echo good > code; git add code; git commit -qm 'the first work'";

/// The registered project `app`, whose daemon runs.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `config` follows the agents in `nook.toml`.
    fn new(max_parallel: u32, config: &str) -> Self {
        let home = TempHome::new();
        let agent = home.path().join("agent.sh");
        let records = home.path().join("records");
        fs::create_dir(&records).expect("the directory should be created");
        let records = records.display();
        let script = AGENT.replace("{move_the_screen}", &keep_printing(".", 50));
        let script = format!("#!/bin/sh\nset -eu\nrecords='{records}'\n{script}");
        write_executable(&agent, &script);
        // Each takes no notice of the arguments that Nook adds for its kind.
        // OpenCode does not start without an argument of the user.
        let deaf = [
            ("claude-code", 4, ""),
            ("codex", 5, ""),
            ("opencode", 1, "\"--standalone\", "),
        ];
        let deaf = deaf.map(|(kind, added, own)| {
            let deaf = home.path().join(format!("deaf-{kind}.sh"));
            let script = format!(
                "#!/bin/sh\nshift {added}\nexec '{}' \"$@\"\n",
                agent.display()
            );
            write_executable(&deaf, &script);
            format!(
                "[[agent]]\nname = \"deaf-{kind}\"\nkind = \"{kind}\"\ncommand = \"{}\"\n\
                 args = [{own}\"work\", \"{{prompt}}\"]\n\
                 interactive_args = [{own}\"talk\", \"{{prompt}}\"]\n",
                deaf.display()
            )
        });
        let deaf = deaf.concat();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let agent = agent.display();
        repo.write_nook_toml(&format!(
            "max_parallel = {max_parallel}\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{agent}\"\nargs = [\"work\", \"{{prompt}}\"]\n\
             interactive_args = [\"talk\", \"{{prompt}}\"]\n\
             [[agent]]\nname = \"mute\"\ncommand = \"{agent}\"\nargs = [\"work\", \"{{prompt}}\"]\n\
             {deaf}{config}"
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let fixture = Self { home, repo };
        fixture.nook(&["daemon", "start"], 0);
        fixture
    }

    /// Runs `nook` with `args`, which must exit with `code`, and returns what it
    /// printed.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> String {
        let mut command: Command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        String::from_utf8(output.stdout).expect("the output is UTF-8")
    }

    fn connection(&self) -> Connection {
        match nook_client::attempt(NookDir::new(self.home.nook_dir())) {
            Ok(Attempt::Ready(connection)) => connection,
            _ => panic!("the daemon should answer"),
        }
    }

    fn start_conversation(&self, id: u64) -> Response {
        let request = Request::StartConversation {
            project: project(),
            task: task_id(id),
        };
        let response = self.connection().request(&request);
        response.expect("the daemon should answer")
    }

    /// Starts a conversation about task `id`, and returns what the agent was told.
    #[track_caller]
    fn talk(&self, id: u64) -> String {
        let told = self.record(&format!("told-{id}"));
        let _ = fs::remove_file(&told);
        match self.start_conversation(id) {
            Response::Task(task) => assert_eq!(task.state, TaskState::Running),
            other => panic!("expected the task, got {other:?}"),
        }
        wait_until(LONG, || fs::read_to_string(&told))
    }

    /// Follows the project, and gives what the daemon sends.
    fn follow(&self) -> Receiver<Response> {
        let subscription = self.connection().subscribe(project());
        let mut subscription = subscription.expect("the request is sent");
        let (sender, messages) = channel();
        thread::spawn(move || {
            while let Ok(message) = subscription.next()
                && sender.send(message).is_ok()
            {}
        });
        messages
    }

    /// Types `line` for the agent of task `id`, and waits until the task has stopped.
    #[track_caller]
    fn say(&self, id: u64, line: &str) -> Task {
        self.send(id, line);
        self.wait_until_stopped(id)
    }

    /// Types `line` for the agent of task `id`, and leaves the conversation.
    #[track_caller]
    fn send(&self, id: u64, line: &str) {
        let size = |length| NonZeroU16::new(length).expect("a size is not 0");
        let size = TerminalSize {
            rows: size(24),
            cols: size(80),
        };
        let attached = self.connection().attach(project(), task_id(id), size);
        let (_reader, writer) = attached.expect("the request is sent");
        let line = format!("{line}\r");
        writer.input(line.as_bytes()).expect("the line is sent");
    }

    fn wait_until_stopped(&self, id: u64) -> Task {
        wait_until(LONG, || {
            let task = self.task(id);
            let state = task.state;
            state.is_finished().then_some(task).ok_or(state)
        })
    }

    fn store(&self) -> EventStore {
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
    }

    fn task(&self, id: u64) -> Task {
        let task = self.store().task(task_id(id));
        task.expect("the task should be read")
    }

    fn details(&self, id: u64) -> TaskDetails {
        let details = self.connection().task_details(project(), task_id(id));
        details.expect("the daemon should answer")
    }

    fn record(&self, name: &str) -> PathBuf {
        self.home.path().join("records").join(name)
    }

    /// Asks for a conversation about task `id`, which must be refused with a message
    /// that contains `reason`, and checks that nothing was recorded.
    #[track_caller]
    fn assert_refused(&self, id: u64, reason: &str) {
        let before = self.store().events(task_id(id)).expect("they are read");
        match self.start_conversation(id) {
            Response::Error { message, .. } => assert!(message.contains(reason), "{message}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        let after = self.store().events(task_id(id)).expect("they are read");
        assert_eq!(after, before);
    }
}

#[track_caller]
fn assert_told(told: &str, parts: &[&str]) {
    for part in parts {
        assert!(told.contains(part), "no {part:?} in:\n{told}");
    }
}

#[test]
fn the_agent_is_told_why_the_task_stopped_and_finds_the_earlier_commits() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    let bad = "echo bad > code; git add code; git commit -qm 'the first work'";
    let fails = format!("{WORKS}; exit 7");
    fixture.nook(&["run", "--wait", WORKS], 0);
    fixture.nook(&["run", "--wait", bad], 4);
    fixture.nook(&["run", "--wait", &fails], 5);
    fixture.nook(&["run", "--wait", "--scope", "src/**", WORKS], 6);
    fixture.nook(&["run", "--wait", "--scope", "src/**", WORKS], 6);
    fixture.nook(&["task", "reject", "5", "--reason", "Use a table"], 0);

    let outside = "code changed (outside the scope src/**)";
    let log = "logs/2/check-1.stdout";
    let stopped: [(u64, TaskState, &[&str]); 5] = [
        (1, TaskState::Passed, &["passed: every check passed"]),
        (
            2,
            TaskState::Failed,
            &["failed: ", "- test exited with code 1", log],
        ),
        (
            3,
            TaskState::Error,
            &["error: the agent exited with code 7"],
        ),
        (4, TaskState::NeedsReview, &["needs review: ", outside]),
        (5, TaskState::Failed, &[outside, "Use a table"]),
    ];
    for (id, state, reasons) in stopped {
        assert_eq!(fixture.task(id).state, state);

        let told = fixture.talk(id);

        assert_told(&told, reasons);
        assert_told(&told, &["git commit -qm 'the first work'", "Then wait"]);
        let commits = fs::read_to_string(fixture.record(&format!("commits-{id}")));
        let commits = commits.expect("the agent wrote it");
        assert!(commits.starts_with("the first work\n"), "{commits}");
        assert_eq!(fixture.details(id).agent_prompt, Some(told));
        fixture.say(id, "true");
    }
}

#[test]
fn a_change_goes_through_the_gates_and_an_earlier_approval_does_not_count_for_it() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--wait", "--scope", "src/**", WORKS], 6);
    fixture.nook(&["task", "approve", "1"], 0);
    let before = fixture.details(1);
    fixture.talk(1);
    assert_eq!(fixture.details(1).decision, None);

    let task = fixture.say(1, "echo more > other");

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let after = fixture.details(1);
    assert_eq!(after.decision, None);
    assert_ne!(after.commit, before.commit);
    assert_eq!(fixture.repo.git(&["show", "nook/1:other"]), "more");
    // Compared with the base of the task, so the first change is judged again.
    let files = |details: &TaskDetails| details.diff.as_ref().map(|diff| diff.files.len());
    assert_eq!((files(&before), files(&after)), (Some(1), Some(2)));
    assert_eq!(after.signals.len(), 2, "{:?}", after.signals);
    assert_eq!(after.checks.last().map(|check| check.run), Some(2));
}

#[test]
fn a_passed_task_stays_passed_with_its_decision_if_nothing_changed() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--wait", "--scope", "src/**", WORKS], 6);
    fixture.nook(&["task", "approve", "1", "--reason", "It is fine"], 0);
    let before = fixture.details(1);

    // The exit code says nothing about work that did not change.
    for (line, end) in [("true", "code 0"), ("exit 3", "code 3")] {
        fixture.talk(1);
        let task = fixture.say(1, line);

        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(
            task.reason,
            format!("nothing changed in the conversation: the agent exited with {end}")
        );
        let after = fixture.details(1);
        assert!(matches!(
            after.decision.as_ref().map(|decision| &decision.verdict),
            Some(Verdict::Approved { reason: Some(reason) }) if reason == "It is fine"
        ));
        assert_eq!(after.decision, before.decision);
        assert_eq!(
            (&after.commit, &after.signals, &after.risk, &after.checks),
            (
                &before.commit,
                &before.signals,
                &before.risk,
                &before.checks
            )
        );
    }
}

#[test]
fn a_task_that_needs_review_still_does_if_nothing_changed() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--wait", "--scope", "src/**", WORKS], 6);
    let before = fixture.details(1);
    fixture.talk(1);

    let task = fixture.say(1, "true");

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let after = fixture.details(1);
    assert_eq!(after.commit, before.commit);
    assert_eq!(after.signals, before.signals);
    let outcomes: Vec<_> = after
        .checks
        .iter()
        .map(|check| (check.run, check.result.outcome))
        .collect();
    assert_eq!(
        outcomes,
        [(1, CheckOutcome::Passed), (2, CheckOutcome::Passed)]
    );
}

#[test]
fn a_conversation_whose_claude_code_ran_no_hook_needs_a_look_unless_nothing_happened() {
    needs_a_look_unless_nothing_happened("claude-code", "Claude Code");
}

#[test]
fn a_conversation_whose_codex_ran_no_hook_needs_a_look_unless_nothing_happened() {
    needs_a_look_unless_nothing_happened("codex", "Codex");
}

#[test]
fn a_conversation_whose_opencode_ran_no_hook_needs_a_look_unless_nothing_happened() {
    needs_a_look_unless_nothing_happened("opencode", "OpenCode");
}

#[track_caller]
fn needs_a_look_unless_nothing_happened(kind: &str, title: &str) {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    let unheard = |run: u32| {
        format!(
            "{title} never told Nook in run {run} that it had started, so Nook does not know what \
             it did and could not have refused anything"
        )
    };
    // The detail can go on with what the user can do.
    let signals = || {
        let signals = fixture.details(1).signals.into_iter();
        let signals = signals.map(|signal| {
            let detail = signal.detail.split(". ").next().map(str::to_owned);
            (signal.kind, detail.unwrap_or_default())
        });
        signals.collect::<Vec<_>>()
    };
    let agent = format!("deaf-{kind}");
    fixture.nook(&["run", "--wait", "--agent", &agent, WORKS], 6);
    assert_eq!(signals(), [(SignalKind::AgentUnheard, unheard(1))]);
    fixture.nook(&["task", "approve", "1"], 0);

    fixture.talk(1);
    let task = fixture.say(1, "/exit");
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);

    // The agent can have done anything outside of the worktree, also if it then fails.
    for (run, line) in [(3, "true"), (4, "exit 3")] {
        fixture.talk(1);
        let task = fixture.say(1, line);

        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
        // The user has decided about the earlier runs.
        assert_eq!(signals(), [(SignalKind::AgentUnheard, unheard(run))]);
        fixture.nook(&["task", "approve", "1"], 0);
    }

    // The stop is for the conversation, and not for the gates that have to run then.
    fixture.talk(1);
    fixture.send(1, "echo > \"$records/heard\"; read -r line");
    wait_until(LONG, || fs::read_to_string(fixture.record("heard")));
    let stopped = fixture.nook(&["task", "stop", "1"], 0);
    let says = "stopped the conversation about task 1. It is verifying now: \
                nothing changed in the conversation: ";
    assert!(stopped.starts_with(says), "{stopped}");
    let task = fixture.wait_until_stopped(1);
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert_eq!(signals(), [(SignalKind::AgentUnheard, unheard(5))]);
}

/// Starts the tasks 1 to 4, each of which has stopped in another way that needs the
/// user: a gate failed, it needs review, the agent failed, and the user rejected it.
fn stop_in_every_way(fixture: &Fixture) {
    let outside = ["run", "--wait", "--scope", "src/**", WORKS];
    let bad = "echo bad > code; git add code; git commit -qm 'the first work'";
    let fails = format!("{WORKS}; echo left > file; exit 7");
    fixture.nook(&["run", "--wait", bad], 4);
    fixture.nook(&outside, 6);
    fixture.nook(&["run", "--wait", &fails], 5);
    fixture.nook(&outside, 6);
    fixture.nook(&["task", "reject", "4", "--reason", "Use a table"], 0);
}

/// Checks that the task of `after` is as it was in `before`, and that no gate ran for
/// the conversation in between.
#[track_caller]
fn assert_as_before(before: &TaskDetails, after: &TaskDetails) {
    assert_eq!(after.task, before.task);
    assert_eq!(
        (&after.commit, &after.risk, &after.diff, &after.decision),
        (&before.commit, &before.risk, &before.diff, &before.decision)
    );
    assert_eq!(after.signals, before.signals);
    assert_eq!(after.checks, before.checks);
    assert_eq!(after.unfinished_checks, before.unfinished_checks);
    assert_eq!((after.runs, after.back_in_run), (before.runs + 1, Some(1)));
}

#[test]
fn a_task_is_as_it_was_after_a_conversation_in_which_nothing_happened() {
    let fixture = Fixture::new(5, GOOD);
    let _stop = StopDaemon(&fixture.home);
    stop_in_every_way(&fixture);
    let states = [1, 2, 3, 4].map(|id| fixture.task(id).state);
    let failed = TaskState::Failed;
    assert_eq!(
        states,
        [failed, TaskState::NeedsReview, TaskState::Error, failed]
    );

    let before = [1, 2, 3, 4].map(|id| fixture.details(id));
    for id in 1..=4 {
        fixture.talk(id);
        assert_eq!(fixture.details(id).back_in_run, None);
    }
    // Enter alone, the command to leave an agent, `f` in the UI, and a stop.
    fixture.say(1, "");
    fixture.say(2, "/exit");
    let finish = Request::FinishSession {
        project: project(),
        task: task_id(3),
    };
    let finished = fixture.connection().request(&finish);
    assert!(
        matches!(finished, Ok(Response::FinishRequested)),
        "{finished:?}"
    );
    let stopped = fixture.nook(&["task", "stop", "4"], 0);
    assert_eq!(
        stopped,
        "stopped the conversation about task 4, in which nothing happened. \
         It is failed as before: Use a table\n"
    );
    let shown = fixture.nook(&["status", "4"], 0);
    assert!(shown.contains("2, nothing happened after run 1"), "{shown}");

    for before in &before {
        let id = before.task.id.get();
        fixture.wait_until_stopped(id);
        assert_as_before(before, &fixture.details(id));
    }

    // It can be checked again as before, with the changes that are not committed.
    fixture.nook(&["task", "recheck", "2"], 0);
    assert_eq!(fixture.wait_until_stopped(2).state, TaskState::NeedsReview);
    let checks = fixture.details(2).checks;
    let runs: Vec<_> = checks.iter().map(|check| check.run).collect();
    assert_eq!(runs, [1, 3]);
}

#[test]
fn a_task_is_as_it_was_also_if_the_daemon_stops_before_or_during_the_conversation() {
    let fixture = Fixture::new(5, GOOD);
    let _stop = StopDaemon(&fixture.home);
    stop_in_every_way(&fixture);
    let before = [1, 2].map(|id| fixture.details(id));
    let restart = || {
        fixture.nook(&["daemon", "stop"], 0);
        fixture.nook(&["daemon", "start"], 0);
    };

    restart();
    fixture.talk(1);
    fixture.talk(2);
    fixture.say(1, "");
    restart();

    for before in &before {
        assert_as_before(before, &fixture.details(before.task.id.get()));
    }
}

#[test]
fn what_an_agent_did_without_a_message_goes_through_the_gates() {
    let fixture = Fixture::new(5, GOOD);
    let _stop = StopDaemon(&fixture.home);
    stop_in_every_way(&fixture);
    let before = [1, 2].map(|id| fixture.details(id));
    fixture.talk(1);
    fixture.talk(2);

    // It wrote a file, and it made a commit without a change.
    let [one, two] = [1, 2].map(|id| fixture.task(id).worktree);
    fs::write(one.join("other"), "more").expect("the file is written");
    let commit = ["commit", "-q", "--allow-empty", "-m", "by the agent"];
    git(&two, &commit);

    assert_eq!(fixture.say(1, "").state, TaskState::Failed);
    assert_eq!(fixture.say(2, "").state, TaskState::NeedsReview);
    assert_eq!(fixture.repo.git(&["show", "nook/1:other"]), "more");
    for before in &before {
        let after = fixture.details(before.task.id.get());
        assert_eq!(after.back_in_run, None);
        assert_ne!(after.commit, before.commit);
        assert_eq!(after.checks.last().map(|check| check.run), Some(2));
    }
}

#[test]
fn an_agent_that_asks_waits_for_the_user_until_it_gets_an_answer() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--wait", "--scope", "src/**", WORKS], 6);
    // Works for a while, which shows on its screen, and then asks.
    fs::write(fixture.record("works"), "").expect("the file is written");
    fixture.talk(1);
    let mut live = LiveTasks::default();
    let messages = fixture.follow();
    let mut read_until = |waits: bool| {
        wait_until(LONG * 2, || {
            live.apply(messages.recv_timeout(LONG).expect("a message should come"));
            let task = &live.task(task_id(1)).expect("it is in the snapshot");
            assert_eq!(task.state, TaskState::Running);
            let is_so = task.waits_for_user() == waits;
            is_so.then_some(()).ok_or(task.activity)
        });
    };

    read_until(true);
    let listed = fixture.nook(&["status"], 0);
    assert!(listed.contains("waits for you"), "{listed}");

    let end = fixture.record("end");
    let waits = wait_until_exists(&format!("'{}'", end.display()));
    fixture.send(1, &waits);
    read_until(false);
    let listed = fixture.nook(&["status"], 0);
    assert!(!listed.contains("waits for you"), "{listed}");

    fs::write(&end, "").expect("the file is written");
    assert_eq!(fixture.wait_until_stopped(1).state, TaskState::NeedsReview);
}

#[test]
fn a_note_is_given_to_the_agent_of_a_conversation_which_is_not_asked_for_one() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    let form = "printf '<nook-note>\\nA retry can %s.\\n</nook-note>\\n'";
    fixture.nook(&["run", "--wait", &format!("{WORKS}; {form} hang")], 6);

    let told = fixture.talk(1);

    assert_told(&told, &["A retry can hang."]);
    assert!(!told.contains(FORM), "{told}");
    // What it prints is for the user who talks to it.
    let task = fixture.say(1, &format!("{form} wait"));
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let details = fixture.details(1);
    let signals: Vec<_> = details.signals.iter().map(|found| &found.detail).collect();
    assert_eq!(signals, ["the agent left a note: A retry can hang."]);
    assert_eq!(details.agent_runs[1].note, None);
    assert_eq!(details.agent_runs[1].last_message, None);
}

#[test]
fn a_moved_branch_is_a_change_although_the_files_are_the_same() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--wait", WORKS], 0);
    fixture.talk(1);

    let task = fixture.say(1, "git branch another");

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let signals = fixture.details(1).signals;
    let kinds: Vec<_> = signals.iter().map(|signal| signal.kind).collect();
    assert_eq!(kinds, [SignalKind::RefChanged]);
}

#[test]
fn a_conversation_starts_at_once_and_takes_no_slot_from_the_queue() {
    let fixture = Fixture::new(1, GOOD);
    let _stop = StopDaemon(&fixture.home);
    let wait = fixture.record("end");
    let waits = wait_until_exists(&format!("'{}'", wait.display()));
    let waits = format!("{WORKS}; {waits}");
    fixture.nook(&["run", "--wait", WORKS], 0);
    fixture.nook(&["run", &waits], 0);
    fixture.nook(&["run", WORKS], 0);
    let state = |id| fixture.task(id).state;
    assert_eq!(state(3), TaskState::Queued);

    fixture.talk(1);

    assert!(!state(2).is_finished());
    assert_eq!(state(3), TaskState::Queued);
    fs::write(&wait, "").expect("the file is written");
    fixture.wait_until_stopped(2);
    fixture.wait_until_stopped(3);
    assert_eq!(state(1), TaskState::Running);
    fixture.say(1, "true");
}

#[test]
fn a_task_in_any_other_state_is_refused_and_the_state_is_named() {
    let fixture = Fixture::new(1, GOOD);
    let _stop = StopDaemon(&fixture.home);
    let wait = fixture.record("end");
    let waits = wait_until_exists(&format!("'{}'", wait.display()));
    fixture.nook(&["run", "--wait", WORKS], 0);
    fixture.nook(&["task", "clean", "1"], 0);
    fixture.nook(&["run", &waits], 0);
    fixture.nook(&["run", WORKS], 0);
    wait_until(LONG, || {
        let state = fixture.task(2).state;
        (state == TaskState::Running).then_some(()).ok_or(state)
    });

    fixture.assert_refused(1, "task 1 is cleaned");
    fixture.assert_refused(2, "task 2 is running");
    fixture.assert_refused(3, "task 3 is queued");

    fs::write(&wait, "").expect("the file is written");
}

#[test]
fn a_task_without_a_ready_worktree_or_an_agent_that_can_talk_is_refused() {
    let setup = format!("{GOOD}[worktree]\nsetup = \"test $NOOK_TASK_ID != 1\"\n");
    let fixture = Fixture::new(3, &setup);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--wait", WORKS], 5);
    fixture.nook(&["run", "--wait", "--agent", "mute", WORKS], 0);
    // Nook tries to push the task after `--wait` has ended, and records why it cannot.
    wait_until(LONG, || fixture.task(2).push_failed.ok_or("no push yet"));

    fixture.assert_refused(1, "the worktree of task 1 was never ready");
    fixture.assert_refused(2, "add `interactive_args`");
}

#[test]
fn a_retry_after_a_conversation_lets_the_agent_work_alone_again() {
    let fixture = Fixture::new(3, GOOD);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--wait", "echo bad > code"], 4);
    fixture.talk(1);
    assert!(fixture.task(1).interactive);
    assert_eq!(fixture.say(1, "true").state, TaskState::Failed);

    fixture.nook(&["task", "retry", "1", "--prompt", WORKS], 0);

    let task = fixture.wait_until_stopped(1);
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert!(!task.interactive);
    assert!(!fixture.details(1).interactive);
}
