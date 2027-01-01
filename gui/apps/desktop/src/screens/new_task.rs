//! The dialog for a new task.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Render, Window, div, prelude::*,
    px,
};
use nook_app_model::ask::Answer;
use nook_app_model::clean::{one_line, sentence};
use nook_app_model::dialog::created;
use nook_app_model::nook_protocol::issue::Issue;
use nook_app_model::nook_protocol::pattern::PathPattern;
use nook_app_model::nook_protocol::queue::Priority;
use nook_app_model::nook_protocol::scheduler::{NewTask, Work};
use nook_app_model::nook_protocol::status::TaskReport;
use nook_app_model::nook_protocol::task::TaskId;
use nook_app_model::{Failure, Machine, ProjectKey, Scope};

use super::decide::cancel;
use super::sending::{Sending, Sends};
use super::{issues, talk, task};
use crate::keys;
use crate::nook::{Nook, ask, said};
use crate::shell::{self, close, close_then, give_keys};
use crate::told::Told;
use crate::ui::button::{button, switch};
use crate::ui::field::{Field, FieldEvent};
use crate::ui::pick::{Choice, Picked, pick};
use crate::ui::sheet::{Dialog, label, well};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::toggle::toggle;
use crate::ui::words::{line, mono, words};

const URGENCY: [(Priority, &str); 3] = [
    (Priority::Low, "Low"),
    (Priority::Normal, "Normal"),
    (Priority::Urgent, "Urgent"),
];

pub fn open(project: ProjectKey, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| NewTaskDialog::new(project, None, window, cx));
    shell::open_to_write(view, NewTaskDialog::has_text, window, cx);
}

pub fn open_for(project: ProjectKey, issue: Issue, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| NewTaskDialog::new(project, Some(issue), window, cx));
    shell::open_to_write(view, NewTaskDialog::has_text, window, cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenList {
    Projects,
    Agents,
}

struct NewTaskDialog {
    project: ProjectKey,
    text: Entity<Field>,
    /// The first one is the default of the project.
    agents: Vec<String>,
    agent: usize,
    issue: Option<Issue>,
    talks: bool,
    creates_more: bool,
    is_advanced: bool,
    scope: Entity<Field>,
    branch: Entity<Field>,
    urgency: usize,
    list: Option<OpenList>,
    sending: Sending,
    sent: Arc<Mutex<Option<Sent>>>,
}

impl Sends for NewTaskDialog {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }

    fn failed(&mut self, failure: &Failure, _: &mut Window, _: &mut Context<Self>) {
        if lock(&self.sent).is_some() {
            let said = said(failure);
            let end = if said.ends_with(['.', '!', '?']) {
                ""
            } else {
                "."
            };
            let again = "Press Start again. If the task is there already, nook opens it.";
            self.sending.problem = Some(format!("{said}{end} {again}").into());
        }
    }
}

/// A task that was sent and has no answer yet, so nobody knows whether it was made.
#[derive(Clone)]
struct Sent {
    project: ProjectKey,
    prompt: String,
    /// The newest one from before.
    last: Option<TaskId>,
}

struct Made {
    task: TaskReport,
    /// By an earlier try, whose answer got lost.
    was_there: bool,
}

fn lock(sent: &Mutex<Option<Sent>>) -> MutexGuard<'_, Option<Sent>> {
    sent.lock().unwrap_or_else(PoisonError::into_inner)
}

/// If the answer got lost the last time, it first looks whether the task is there. It blocks.
fn make(
    machine: &Machine,
    project: &ProjectKey,
    new: NewTask,
    sent: &Mutex<Option<Sent>>,
) -> Answer<Made> {
    let made = |task, was_there| {
        *lock(sent) = None;
        Ok(Made { task, was_there })
    };
    let (Work::Prompt(prompt) | Work::Conversation(Some(prompt))) = &new.work else {
        // Nothing tells it from another one.
        return made(machine.new_task(new)?, false);
    };
    let prompt = prompt.clone();
    let before = { lock(sent).clone() };
    let before = before.filter(|it| it.project == *project && it.prompt == prompt);
    let last = match before {
        Some(before) => {
            if let Some(task) = machine.made_since(project, before.last, &prompt)? {
                return made(task, true);
            }
            before.last
        }
        None => machine.last_task(project)?,
    };
    *lock(sent) = Some(Sent {
        project: project.clone(),
        prompt: prompt.clone(),
        last,
    });
    let failure = match machine.new_task(new) {
        Ok(task) => return made(task, false),
        Err(failure) => failure,
    };
    if failure.is_refusal() {
        *lock(sent) = None;
    } else if let Ok(Some(task)) = machine.made_since(project, last, &prompt) {
        return made(task, true);
    }
    Err(failure)
}

impl NewTaskDialog {
    fn new(
        project: ProjectKey,
        issue: Option<Issue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| {
            let mut field = Field::new("Describe the task", cx)
                .rows(6, 14)
                .enter_is_new_line();
            if let Some(issue) = &issue {
                field.set_text(issue.text(), cx);
            }
            field
        });
        let scope = cx.new(|cx| Field::new("src/** tests/**", cx).mono());
        let branch = cx.new(|cx| Field::new("Named after the task", cx).mono());
        for field in [&text, &scope, &branch] {
            cx.subscribe_in(field, window, |view, _, event, window, cx| match event {
                FieldEvent::Submitted => view.start(window, cx),
                FieldEvent::Changed => view.sending.problem = None,
            })
            .detach();
        }
        let mut dialog = Self {
            project,
            text,
            agents: Vec::new(),
            agent: 0,
            issue,
            talks: false,
            creates_more: false,
            is_advanced: false,
            scope,
            branch,
            urgency: 1,
            list: None,
            sending: Sending::default(),
            sent: Arc::default(),
        };
        dialog.ask_agents(window, cx);
        dialog
    }

    fn ask_agents(&mut self, window: &Window, cx: &Context<Self>) {
        (self.agents, self.agent) = (Vec::new(), 0);
        let of = self.project.clone();
        let asked = of.clone();
        ask(
            move |machine| machine.agents(&of),
            move |view: &mut Self, answer, _, cx| {
                // Those of another project are not waited for.
                if view.project != asked {
                    return;
                }
                match answer {
                    Ok(agents) => view.agents = agents,
                    Err(failure) => view.sending.problem = Some(said(&failure).into()),
                }
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn has_text(&self, cx: &App) -> bool {
        let text = self.text.read(cx).text();
        let is_of_issue = { self.issue.as_ref() }.is_some_and(|issue| issue.text() == text);
        let others = [&self.scope, &self.branch];
        !text.is_empty() && !is_of_issue
            || others.iter().any(|field| !field.read(cx).text().is_empty())
    }

    fn new_task(&self, cx: &App) -> Result<NewTask, String> {
        let text = self.text.read(cx).text().to_owned();
        let is_empty = text.trim().is_empty();
        if is_empty && !self.talks {
            return Err("Say what the agent should do.".to_owned());
        }
        let scope = self
            .scope
            .read(cx)
            .text()
            .split_whitespace()
            .map(str::parse);
        let scope: Result<Vec<PathPattern>, _> = scope.collect();
        let scope = scope.map_err(|error| {
            format!(
                "{}. Change it under Files.",
                sentence(&one_line(&error.to_string()))
            )
        })?;
        let branch = self.branch.read(cx).text().trim().to_owned();
        let work = if self.talks {
            Work::Conversation((!is_empty).then_some(text))
        } else {
            Work::Prompt(text)
        };
        Ok(NewTask {
            agent: self.agents.get(self.agent).cloned(),
            issue: self.issue.clone(),
            scope,
            branch: (!branch.is_empty()).then_some(branch),
            priority: URGENCY[self.urgency].0,
            ..NewTask::new(self.project.project.clone(), work)
        })
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending.is_sent() {
            return;
        }
        let new = match self.new_task(cx) {
            Ok(new) => new,
            Err(problem) => {
                self.sending.problem = Some(problem.into());
                return cx.notify();
            }
        };
        let key = self.project.clone();
        let (project, sent) = (key.clone(), self.sent.clone());
        let (talks, text) = (self.talks, self.text.read(cx).text().to_owned());
        self.send(
            "The new task is not started.",
            move |machine| make(machine, &project, new, &sent),
            |made| {
                Told::done(if made.was_there {
                    format!("Task {} was made already.", made.task.id)
                } else {
                    created(&made.task)
                })
            },
            move |dialog, made, window, cx| {
                let stays = dialog.update(cx, |dialog, cx| dialog.go_on(&text, window, cx));
                if stays.unwrap_or(false) {
                    return;
                }
                let key = key.task(made.task.id);
                close_then(
                    dialog,
                    window,
                    cx,
                    move |was_in_front, shell, window, cx| {
                        if !was_in_front {
                            return;
                        }
                        if shell.is_board_in_front() && *shell.scope() != Scope::All {
                            shell.show(&key, window, cx);
                        }
                        if talks {
                            talk::open(key, window, cx);
                        } else if made.was_there {
                            // The person should see that it is the one that they mean.
                            task::open(key, window, cx);
                        }
                    },
                );
            },
            window,
            cx,
        );
    }

    /// Returns whether the dialog is there for one more task than that with the `sent` text.
    fn go_on(&mut self, sent: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.creates_more {
            self.sending.end();
            self.issue = None;
            if self.text.read(cx).text() == sent {
                self.text.update(cx, |text, cx| text.set_text("", cx));
            }
            give_keys(&cx.weak_entity(), self.text.focus_handle(cx), window, cx);
            cx.notify();
        }
        self.creates_more
    }

    fn choose_project(&mut self, picked: Picked, window: &mut Window, cx: &mut Context<Self>) {
        self.list = match picked {
            Picked::Opened(is_open) => is_open.then_some(OpenList::Projects),
            Picked::One(at) => {
                let snapshot = Nook::read(cx).snapshot().clone();
                if let Some(project) = snapshot.projects.get(at)
                    && project.key != self.project
                {
                    self.project = project.key.clone();
                    // It is one of the other repository.
                    self.issue = None;
                    self.ask_agents(window, cx);
                }
                None
            }
        };
        cx.notify();
    }

    fn advanced(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let urgency = switch(
            "urgency",
            URGENCY.map(|(_, name)| name),
            self.urgency,
            move |to, _, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.urgency = to;
                    cx.notify();
                });
            },
        );
        let part = |name: &'static str, field: &Entity<Field>, cx: &App| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .child(label(name, cx))
                .child(well(field.clone(), cx))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(part("Files that it may change", &self.scope, cx))
                    .child(part("Branch", &self.branch, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(label("Priority", cx).flex_none())
                    .child(urgency),
            )
    }
}

impl Focusable for NewTaskDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.focus_handle(cx)
    }
}

impl Render for NewTaskDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let snapshot = Nook::read(cx).snapshot().clone();
        let projects = snapshot.projects.iter().map(|project| {
            let name = project.key.project.to_string();
            let about = if name == project.label {
                String::new()
            } else {
                name
            };
            Choice {
                name: project.label.clone().into(),
                about: about.into(),
            }
        });
        let chosen = { snapshot.projects.iter() }
            .position(|project| project.key == self.project)
            .unwrap_or_default();
        let agents = self.agents.iter().enumerate().map(|(at, agent)| Choice {
            name: one_line(agent).into(),
            about: if at == 0 {
                "The default of the project"
            } else {
                ""
            }
            .into(),
        });
        let (of_projects, of_agents) = (cx.entity().downgrade(), cx.entity().downgrade());
        let (of_talks, of_more) = (cx.entity().downgrade(), cx.entity().downgrade());
        let project = pick(
            "project",
            projects.collect(),
            chosen,
            self.list == Some(OpenList::Projects),
            move |picked, window, cx| {
                let _ = of_projects.update(cx, |view, cx| view.choose_project(picked, window, cx));
            },
        );
        let agent = pick(
            "agent",
            agents.collect(),
            self.agent,
            self.list == Some(OpenList::Agents),
            move |picked, _, cx| {
                let _ = of_agents.update(cx, |view, cx| {
                    view.list = match picked {
                        Picked::Opened(is_open) => is_open.then_some(OpenList::Agents),
                        Picked::One(at) => {
                            view.agent = at;
                            None
                        }
                    };
                    cx.notify();
                });
            },
        );
        let (key, has_text) = (self.project.clone(), self.has_text(cx));
        let from_issue = div()
            .id("from-issue")
            .flex_none()
            .cursor_pointer()
            .child(label("From a GitHub issue", cx).text_color(theme.ink))
            .on_click(move |_, window, cx| {
                // What is written here is still here after the task for the issue.
                if !has_text {
                    close(window, cx);
                }
                issues::open(key.clone(), window, cx);
            });
        let issue = self.issue.as_ref().map(|issue| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(mono(format!("Issue #{}", issue.number), 11.5, theme.muted).flex_none())
                .child(line(one_line(&issue.title), 13., theme.ink).flex_1())
                .child(
                    button("no-issue", "Leave it out")
                        .quiet()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.issue = None;
                            cx.notify();
                        })),
                )
        });
        let part = |name: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().flex().child(label(name, cx).flex_1()))
        };
        let mark = if self.is_advanced { "⌄" } else { "›" };
        let advanced = div()
            .id("advanced")
            .flex()
            .flex_none()
            .gap(px(8.))
            .cursor_pointer()
            .child(words(mark, 13., theme.muted).w(px(8.)))
            .child(words("Advanced", 13., theme.body))
            .on_click(cx.listener(|view, _, _, cx| {
                view.is_advanced = !view.is_advanced;
                cx.notify();
            }));
        let talks = toggle(
            "talks",
            "Talk with the agent instead of letting it work alone",
            self.talks,
            move |is_on, _, cx| {
                let _ = of_talks.update(cx, |view, cx| {
                    view.talks = is_on;
                    cx.notify();
                });
            },
        );
        let more = toggle(
            "more",
            "Create more",
            self.creates_more,
            move |is_on, _, cx| {
                let _ = of_more.update(cx, |view, cx| {
                    view.creates_more = is_on;
                    cx.notify();
                });
            },
        );
        let mut dialog = Dialog::new("New task")
            .child(part("Project").child(project))
            .children(issue)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .child(label("What should the agent do?", cx).flex_1())
                            .child(from_issue),
                    )
                    .child(well(self.text.clone(), cx)),
            )
            .child(part("Agent").child(agent))
            .child(talks)
            .child(advanced);
        if self.is_advanced {
            dialog = dialog.child(self.advanced(cx));
        }
        dialog.problem.clone_from(&self.sending.problem);
        dialog.width = 540.;
        dialog.has_cross = true;
        dialog.left = Some(more.into_any_element());
        let start = button("start", "Start")
            .main(true)
            .disabled(self.sending.is_sent());
        let start = start.on_click(cx.listener(|view, _, window, cx| view.start(window, cx)));
        dialog.buttons = vec![cancel(), start];
        div()
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| view.start(window, cx)))
            .child(dialog.build(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::fake::{Fake, key, until, window};
    use crate::screens::task::TaskWindow;
    use crate::shell::tests::said;

    #[gpui::test]
    fn a_conversation_opens_only_if_the_person_did_not_go_on_to_something_else(
        cx: &mut TestAppContext,
    ) {
        for goes_on in [false, true] {
            let mut app = cx.new_app();
            let fake = Fake::new();
            let (shell, _files, cx) = window(&fake, &mut app);
            let dialog = |cx: &mut VisualTestContext| {
                shell.read_with(cx, |shell, _| shell.front::<NewTaskDialog>())
            };
            cx.update(|window, cx| open(key(1).of_project(), window, cx));
            let asked = dialog(cx).unwrap();
            cx.update(|_, cx| asked.update(cx, |asked, _| asked.talks = true));
            fake.state().holds = Some("run");
            cx.update(|window, cx| asked.update(cx, |asked, cx| asked.start(window, cx)));
            until(cx, |_| fake.count("run") > 0);
            if goes_on {
                cx.update(|window, cx| open(key(1).of_project(), window, cx));
            }
            fake.state().holds = None;
            until(cx, |cx| said(&shell, cx).starts_with("Created task 7"));
            cx.run_until_parked();
            let talks = shell.read_with(cx, |shell, _| shell.front::<talk::Talk>().is_some());
            assert_eq!(talks, !goes_on);
            assert_eq!(dialog(cx).is_some(), goes_on);
        }
    }

    #[gpui::test]
    fn a_task_whose_answer_got_lost_is_not_created_twice(cx: &mut TestAppContext) {
        let fake = Fake::new();
        let (shell, _files, cx) = window(&fake, cx);
        cx.simulate_keystrokes("cmd-n");
        cx.simulate_input("fix it");
        let problem = |cx: &mut VisualTestContext| {
            let dialog = shell.read_with(cx, |shell, _| shell.front::<NewTaskDialog>());
            dialog.and_then(|it| it.read_with(cx, |it, _| it.sending.problem.clone()))
        };
        let press = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(3));
            cx.simulate_keystrokes("cmd-enter");
        };
        // The daemon is gone before it answers, and nobody can look.
        fake.state().stops = true;
        press(cx);
        until(cx, |cx| problem(cx).is_some());
        assert!(
            problem(cx)
                .unwrap()
                .ends_with("Press Start again. If the task is there already, nook opens it.")
        );
        fake.state().stops = false;
        press(cx);
        until(cx, |cx| said(&shell, cx) == "Task 7 was made already.");
        assert_eq!(fake.count("run"), 1);
        assert!(shell.read_with(cx, |shell, _| shell.front::<TaskWindow>().is_some()));
    }
}
