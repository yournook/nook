//! The commands that a text of Nook names, for a user who works with another machine.
//!
//! The daemon does not know from where it is asked, so it says `nook task drop 3`. Whoever
//! pastes that on their own machine would drop the task there that has the same number. The
//! same goes for the settings in `~/.nook/nook.toml`, which each machine has.

use nook_core::config::IS_PERSONAL;
use nook_core::event::{Event, NOTHING_CHECKED, SignalKind};
use nook_core::issue::known::IssueSync;
use nook_core::protocol::Response;
use nook_core::status::TaskReport;
use nook_core::task::TaskState;

use crate::ssh::Host;

/// What `nook --host` refuses, because it is about the machine on which it runs.
const ONLY_THERE: [&str; 5] = ["daemon", "hook", "init", "project relocate", "self"];

/// The settings of the user for every project.
const SETTINGS: &str = "~/.nook/nook.toml";

impl Host {
    /// How the user calls nook with `arguments` for the daemon there.
    #[must_use]
    pub fn command(&self, arguments: &str) -> String {
        format!("nook --host {self} {arguments}")
    }

    /// `text`, which Nook wrote, with each command in backticks as the user calls it for the
    /// daemon there. One that has to run there is said to be on that machine, and so are a
    /// command of `gh`, whose login each machine has for itself, and the settings of the user,
    /// unless it is one that [the program here reads](IS_PERSONAL).
    #[must_use]
    pub fn commands_in(&self, text: &str) -> String {
        let mut parts = text.split("`nook ");
        let before = parts.next().unwrap_or_default().to_owned();
        let named = parts.map(|part| {
            let is_only_there = ONLY_THERE.iter().any(|command| part.starts_with(command));
            match part.split_once('`') {
                Some((arguments, rest)) if is_only_there => {
                    format!("`nook {arguments}` on {self}{rest}")
                }
                _ => format!("`{}", self.command(part)),
            }
        });
        let text = before + &named.collect::<String>();
        let mut parts = text.split("`gh ");
        let before = parts.next().unwrap_or_default().to_owned();
        let named = parts.map(|part| match part.split_once('`') {
            Some((arguments, rest)) => format!("`gh {arguments}` on {self}{rest}"),
            None => format!("`gh {part}"),
        });
        let text = before + &named.collect::<String>();
        let settings = format!("{SETTINGS} on {self}");
        let parts = text.split(IS_PERSONAL);
        let named: Vec<_> = parts
            .map(|part| part.replace(SETTINGS, &settings))
            .collect();
        named.join(IS_PERSONAL)
    }

    /// `response` of the daemon there, with the commands in what Nook wrote as
    /// [`Self::commands_in`] gives them. What a person or an agent wrote stays.
    pub(crate) fn commands_of(&self, mut response: Response) -> Response {
        for text in texts_of(&mut response) {
            *text = self.commands_in(text);
        }
        for (state, reason) in reasons_of(&mut response) {
            *reason = self.reason_in(state, reason);
        }
        response
    }

    /// Why a task is in `state`. Nook wrote all of it only if the state is Error, because of an
    /// error of its own or of the settings. In any other, a person or an agent can have written
    /// a part, so only the sentence about the missing gate is for the machine there.
    fn reason_in(&self, state: TaskState, reason: &str) -> String {
        if state == TaskState::Error {
            return self.commands_in(reason);
        }
        reason.replace(NOTHING_CHECKED, &self.commands_in(NOTHING_CHECKED))
    }
}

/// The texts of `response` that Nook wrote and that can name a command. Why a pull request is
/// too early is none of them: it goes back to the daemon with the rest of the plan, which has
/// to be the same there. So whoever shows it calls [`Host::commands_in`].
fn texts_of(response: &mut Response) -> Vec<&mut String> {
    match response {
        Response::Error { message, .. } => vec![message],
        Response::Snapshot(snapshot) => {
            let tasks = snapshot.tasks.iter_mut();
            let texts = tasks.flat_map(|task| {
                let failed = task.push_failed.as_mut().map(|it| &mut it.detail);
                let unreachable = task.pull_request_unreachable.as_mut();
                let unreachable = unreachable.map(|it| &mut it.detail);
                failed.into_iter().chain(unreachable)
            });
            texts.collect()
        }
        Response::Event(recorded) => match &mut recorded.event {
            Event::PushFailed(failed) => vec![&mut failed.detail],
            Event::PullRequestUnreachable(unreachable) => vec![&mut unreachable.detail],
            _ => Vec::new(),
        },
        Response::TaskDetails(details) => {
            let failed = details.push_failed.as_mut().map(|it| &mut it.detail);
            let unreachable = details.pull_request_unreachable.as_mut();
            let unreachable = unreachable.map(|it| &mut it.detail);
            // The detail of another signal can quote what an agent wrote.
            let signals = details.signals.iter_mut();
            let no_gate = signals.filter(|signal| signal.kind == SignalKind::NoGate);
            let texts = failed.into_iter().chain(unreachable);
            let texts = texts.chain(details.cannot_resume.as_mut());
            texts.chain(no_gate.map(|it| &mut it.detail)).collect()
        }
        Response::TasksRefused { mistakes } | Response::FileRefused { mistakes } => {
            mistakes.iter_mut().map(|it| &mut it.message).collect()
        }
        Response::ProjectAdded(added) => added.kind_hints.iter_mut().collect(),
        Response::Tasks { issues, hints, .. } => {
            let about_issues = issues.iter_mut().flat_map(|issues| texts_about(issues));
            about_issues.chain(hints).collect()
        }
        Response::IssueSync { issues } => issues.iter_mut().flat_map(texts_about).collect(),
        Response::IssuesSynced { issues, .. } => texts_about(issues).collect(),
        _ => Vec::new(),
    }
}

/// Why each task of `response` is in its state.
fn reasons_of(response: &mut Response) -> Vec<(TaskState, &mut String)> {
    fn of(task: &mut TaskReport) -> (TaskState, &mut String) {
        (task.state, &mut task.reason)
    }
    match response {
        Response::Snapshot(snapshot) => {
            let tasks = snapshot.tasks.iter_mut();
            tasks.map(|task| (task.state, &mut task.reason)).collect()
        }
        Response::Event(recorded) => match &mut recorded.event {
            Event::StateChanged(change) => vec![(change.to, &mut change.reason)],
            _ => Vec::new(),
        },
        Response::TaskDetails(details) => vec![of(&mut details.task)],
        Response::Task(task) => vec![of(task)],
        Response::TasksRequested { tasks } => tasks.iter_mut().map(|it| of(&mut it.task)).collect(),
        Response::FileApplied { created, changed } => {
            let tasks = created.iter_mut().chain(changed);
            tasks.map(|it| of(&mut it.task)).collect()
        }
        Response::Tasks { tasks, .. }
        | Response::IssuesSynced { tasks, .. }
        | Response::BehindChanged { tasks } => tasks.iter_mut().map(of).collect(),
        _ => Vec::new(),
    }
}

fn texts_about(issues: &mut IssueSync) -> impl Iterator<Item = &mut String> {
    let reasons = issues.left_out.iter_mut().map(|issue| &mut issue.reason);
    reasons
        .chain(&mut issues.problem)
        .chain(&mut issues.no_tasks)
}

#[cfg(test)]
mod tests {
    use nook_core::config::IS_PERSONAL;
    use nook_core::event::NOTHING_CHECKED;
    use nook_core::paths::NookDir;
    use nook_core::protocol::Response;
    use serde_json::{Deserializer, Value};

    use crate::ssh::Host;

    /// One of every answer of the daemon, as the tests of the protocol have them.
    const ANSWERS: [&str; 10] = [
        include_str!("../../nook-core/tests/golden/protocol/behind.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/file_plan.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/issue.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/projects.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/pull_request.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/run_all.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/shared.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/status.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/subscription.jsonl"),
        include_str!("../../nook-core/tests/golden/protocol/task.jsonl"),
    ];

    /// Where Nook names commands in an answer, and in how many of [`ANSWERS`].
    const SAID: [(&str, usize); 13] = [
        ("/message", 8),
        ("/mistakes/0/message", 2),
        ("/data/detail", 2),
        ("/issues/problem", 3),
        ("/issues/no_tasks", 3),
        ("/issues/left_out/0/reason", 3),
        ("/hints/0", 1),
        ("/kind_hints/0", 5),
        ("/cannot_resume", 1),
        ("/push_failed/detail", 1),
        ("/pull_request_unreachable/detail", 1),
        ("/tasks/0/push_failed/detail", 1),
        ("/tasks/0/pull_request_unreachable/detail", 1),
    ];

    #[test]
    fn what_the_daemon_says_names_the_commands_for_the_other_machine() {
        const HERE: &str = "`nook task drop 9`";
        const THERE: &str = "`nook --host build task drop 9`";
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        let read = |value: &Value| serde_json::from_value::<Response>(value.clone()).ok();
        let mut counts = SAID.map(|(path, _)| (path, 0));
        for sample in ANSWERS
            .iter()
            .flat_map(|samples| Deserializer::from_str(samples).into_iter::<Value>())
        {
            let mut here = sample.unwrap();
            if read(&here).is_none() {
                continue; // It is a request.
            }
            // What a person wrote, and what goes back to the daemon, stay.
            for path in ["/tasks/0/prompt", "/issues/left_out/0/title", "/title"] {
                if let Some(text) = here.pointer_mut(path) {
                    *text = HERE.into();
                }
            }
            if here["type"] == "pull_request_plan" {
                here["target"]["early"] = HERE.into();
            }
            let mut there = here.clone();
            for (path, count) in &mut counts {
                if let Some(text) = here.pointer_mut(path) {
                    *text = HERE.into();
                    *there.pointer_mut(path).unwrap() = THERE.into();
                    *count += 1;
                }
            }
            let named = build.commands_of(read(&here).unwrap());
            assert_eq!(named, read(&there).unwrap());
        }
        assert_eq!(counts, SAID);
    }

    /// Every sample of an answer after `edit`, which says whether it is about this one.
    fn answers(edit: impl Fn(&mut Value) -> bool) -> Vec<Response> {
        let samples = ANSWERS.into_iter();
        let values = samples.flat_map(|it| Deserializer::from_str(it).into_iter::<Value>());
        values
            .filter_map(|value| {
                let mut value = value.unwrap();
                serde_json::from_value::<Response>(value.clone()).ok()?;
                edit(&mut value).then(|| serde_json::from_value(value).unwrap())
            })
            .collect()
    }

    #[test]
    fn the_reason_of_a_task_is_for_the_other_machine_only_if_it_is_an_error_of_nook() {
        const HERE: &str = "it is missing in ~/.nook/nook.toml";
        const THERE: &str = "it is missing in ~/.nook/nook.toml on build";
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        let with = |state: &str, reason: &str| {
            answers(|value| {
                let places = [
                    ("/state", "/reason"),
                    ("/tasks/0/state", "/tasks/0/reason"),
                    ("/created/0/state", "/created/0/reason"),
                    ("/changed/0/state", "/changed/0/reason"),
                    ("/data/to", "/data/reason"),
                ];
                let mut found = false;
                for (of_state, of_reason) in places {
                    if value.pointer(of_state).is_some() && value.pointer(of_reason).is_some() {
                        *value.pointer_mut(of_state).unwrap() = state.into();
                        *value.pointer_mut(of_reason).unwrap() = reason.into();
                        found = true;
                    }
                }
                found
            })
        };
        let named = |responses: Vec<Response>| {
            let responses = responses.into_iter();
            responses
                .map(|it| build.commands_of(it))
                .collect::<Vec<_>>()
        };
        assert_eq!(named(with("error", HERE)), with("error", THERE));
        assert_eq!(named(with("failed", HERE)), with("failed", HERE));
        let no_gate = |after: &str| {
            let said = NOTHING_CHECKED.replace("nook.toml has", &format!("nook.toml{after} has"));
            with("needs_review", &format!("{said}, and a note: {HERE}"))
        };
        assert_eq!(named(no_gate("")), no_gate(" on build"));
        let all = with("error", HERE);
        let kinds = |is_kind: fn(&Response) -> bool| all.iter().any(is_kind);
        assert!(kinds(|it| matches!(it, Response::Task(_))));
        assert!(kinds(|it| matches!(it, Response::Tasks { .. })));
        assert!(kinds(|it| matches!(it, Response::BehindChanged { .. })));
        assert!(kinds(|it| matches!(it, Response::FileApplied { .. })));
        assert!(kinds(|it| matches!(it, Response::TaskDetails(_))));
        assert!(kinds(|it| matches!(it, Response::Snapshot(_))));
        assert!(kinds(|it| matches!(it, Response::Event(_))));
    }

    #[test]
    fn only_the_signal_that_no_gate_ran_names_the_settings_of_the_other_machine() {
        const HERE: &str = "no gate in ~/.nook/nook.toml";
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        let with = |no_gate: &str| {
            answers(|value| {
                let Some(signals) = value.get_mut("signals") else {
                    return false;
                };
                signals[0]["kind"] = "no_gate".into();
                signals[0]["detail"] = no_gate.into();
                signals[1]["detail"] = HERE.into();
                true
            })
        };
        let details = with(HERE);
        assert_eq!(details.len(), 1);
        let named: Vec<_> = { details.into_iter() }
            .map(|it| build.commands_of(it))
            .collect();
        assert_eq!(named, with("no gate in ~/.nook/nook.toml on build"));
    }

    #[test]
    fn a_setting_that_belongs_to_each_person_stays_one_of_this_machine() {
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        let text =
            format!("nook.toml is not valid:\nnotify.sound: {IS_PERSONAL}\n~/.nook/nook.toml");
        assert_eq!(build.commands_in(&text), format!("{text} on build"));
    }

    #[test]
    fn each_command_in_a_text_is_for_the_other_machine() {
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        for (text, expected) in [
            ("no command, `git push`", "no command, `git push`"),
            (
                "run `nook task change 9 --not-after 1`, or `nook task drop 9`",
                "run `nook --host build task change 9 --not-after 1`, or \
                 `nook --host build task drop 9`",
            ),
            (
                "`nook project start` starts it again",
                "`nook --host build project start` starts it again",
            ),
            (
                "run `nook init` in it, or `nook project relocate <project>` if it was moved",
                "run `nook init` on build in it, or `nook project relocate <project>` on build \
                 if it was moved",
            ),
            (
                "run `nook daemon stop`, then `nook self update`",
                "run `nook daemon stop` on build, then `nook self update` on build",
            ),
            (
                "run `gh auth login`, or `gh auth status` shows the login",
                "run `gh auth login` on build, or `gh auth status` on build shows the login",
            ),
            ("this was cut: `gh auth", "this was cut: `gh auth"),
            (
                "add an [[agent]] to ~/.nook/nook.toml or to nook.toml",
                "add an [[agent]] to ~/.nook/nook.toml on build or to nook.toml",
            ),
        ] {
            assert_eq!(build.commands_in(text), expected);
        }
    }
}
