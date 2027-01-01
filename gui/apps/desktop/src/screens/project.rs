//! What can be done about a whole project: to add one, to stop it, and to start it again.

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, PathPromptOptions, Pixels,
    Point, Render, Window, div, prelude::*, px,
};
use nook_app_model::card::Now;
use nook_app_model::clean::{everything, one_line, sentence};
use nook_app_model::nook_client::text::age;
use nook_app_model::nook_client::unexpected;
use nook_app_model::nook_protocol::init::{Draft, NO_GATE, NookToml};
use nook_app_model::nook_protocol::project::protocol::{AddedProject, HowAdded, ProposedFile};
use nook_app_model::nook_protocol::protocol::{Request, Response};
use nook_app_model::nook_protocol::stop::Stop;
use nook_app_model::{Failure, Machine, ProjectKey, Scope};

use super::decide::cancel;
use super::issues;
use super::menu::{Item, Menu};
use super::sending::{Sending, Sends};
use crate::keys;
use crate::nook::{Nook, ask, order, said};
use crate::shell::{self, Shell, close_then, close_view, warn};
use crate::told::Told;
use crate::ui::button::button;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::sheet::{Dialog, label, well};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{mono, strong, words};

const NOT_ADDED: &str = "The project is not added.";

/// The sentence over the board while nothing of the project starts.
#[must_use]
pub fn stopped(project: &str, stop: &Stop, now: Now<'_>) -> String {
    let why = sentence(&one_line(&stop.to_string()));
    format!("{project}: {why}, {} ago.", age(stop.at, now.at))
}

/// The menu of a project in the sidebar.
pub fn open_menu(key: &ProjectKey, place: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let snapshot = Nook::read(cx).snapshot().clone();
    let Some(project) = snapshot.project(&key.project) else {
        return;
    };
    let (show, of_issues, to_change) = (key.clone(), key.clone(), key.clone());
    let change = if project.stop().is_some() {
        Item::new(
            "Start",
            "Lets agents and gates start again",
            move |window, cx| {
                let key = to_change.clone();
                shell::with(window, cx, move |_, window, cx| start(key, window, cx));
            },
        )
    } else {
        Item::new("Stop", "No agent and no gate starts", move |window, cx| {
            let key = to_change.clone();
            let view = cx.new(|cx| StopProject::new(key, window, cx));
            let has_text = |view: &StopProject, cx: &App| !view.why.read(cx).text().is_empty();
            shell::open_to_write(view, has_text, window, cx);
        })
    };
    let items = vec![
        Item::new("Show", "The board of this project", move |window, cx| {
            let scope = Scope::Project(show.project.clone());
            shell::with(window, cx, move |shell, window, cx| {
                shell.go_to(scope, window, cx);
            });
        }),
        Item::new("Issues", "The open ones on GitHub", move |window, cx| {
            issues::open(of_issues.clone(), window, cx);
        }),
        change,
    ];
    let menu = cx.new(|cx| Menu::at(place, project.label.clone(), items, cx));
    shell::open_menu(menu, window, cx);
}

/// Lets agents and gates of the project start again.
pub fn start<V: 'static>(key: ProjectKey, window: &Window, cx: &Context<V>) {
    order(
        move |machine| machine.start_project(&key),
        |_, answer, window, cx| {
            let told = match answer {
                Ok(()) => Told::done("The project goes on."),
                Err(failure) => Told::failed("The project does not go on.", &failure),
            };
            told.tell(window, cx);
        },
        window,
        cx,
    );
}

struct StopProject {
    key: ProjectKey,
    why: Entity<Field>,
    sending: Sending,
}

impl Sends for StopProject {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

impl StopProject {
    fn new(key: ProjectKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let why = cx.new(|cx| Field::new("", cx));
        cx.subscribe_in(&why, window, |view, _, event, window, cx| {
            if matches!(event, FieldEvent::Submitted) && view.sending.takes_enter(cx) {
                view.stop(window, cx);
            }
        })
        .detach();
        Self {
            key,
            why,
            sending: Sending::default(),
        }
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (key, why) = (self.key.clone(), self.why.read(cx).text().to_owned());
        self.send(
            "The project is not stopped.",
            move |machine| machine.stop_project(&key, &why),
            |_| Told::done("The project is stopped. What runs now goes on."),
            |dialog, _, window, cx| close_view(dialog, window, cx),
            window,
            cx,
        );
    }
}

impl Focusable for StopProject {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.why.focus_handle(cx)
    }
}

impl Render for StopProject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sending.draw(cx);
        let theme = cx.theme().clone();
        let name = { Nook::read(cx).snapshot().project(&self.key.project) }
            .map_or_else(String::new, |project| project.label.clone());
        let about = "No agent and no gate starts until you start the project again. What runs now \
                     goes on.";
        let mut dialog = Dialog::new(format!("Stop {name}?"))
            .child(words(about, 14., theme.body))
            .child(label("Why, if you want to keep it", cx))
            .child(well(self.why.clone(), cx));
        dialog.problem.clone_from(&self.sending.problem);
        let stop = button("stop", "Stop")
            .main(true)
            .disabled(self.sending.is_sent());
        let stop = stop.on_click(cx.listener(|view, _, window, cx| view.stop(window, cx)));
        dialog.buttons = vec![cancel(), stop];
        div().key_context("Dialog").child(dialog.build(cx))
    }
}

/// Lets the person choose a repository, and asks about its `nook.toml` if it has none.
pub fn add(window: &mut Window, cx: &mut App) {
    shell::with(window, cx, |_, window, cx| {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add".into()),
        });
        cx.spawn_in(window, async move |shell, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            // The window can be closed by now.
            let _ = shell.update_in(cx, |_, window, cx| propose(dir, window, cx));
        })
        .detach();
    });
}

fn propose(dir: PathBuf, window: &Window, cx: &Context<Shell>) {
    let of = dir.clone();
    ask(
        move |machine| match machine.request(&Request::ProposeProject {
            dir: of,
            presets: None,
        })? {
            Response::ProjectProposed { file } => Ok(file),
            other => Err(unexpected(other).into()),
        },
        move |shell, answer, window, cx| match answer {
            Ok(Some(_)) if !shell.is_board_in_front() => {
                let why = "You went on to something else. Close it, and add the project again.";
                Told::wrong(NOT_ADDED, why).tell(Some(window), cx);
            }
            Ok(Some(file)) => {
                let view = cx.new(|cx| NewProject::new(dir, file, cx));
                shell::open(view, window, cx);
            }
            Ok(None) => order(
                move |machine| add_project(machine, dir, None),
                |_, answer, mut window, cx| {
                    let told = match &answer {
                        Ok(added) => arrived(added),
                        Err(failure) => Told::failed(NOT_ADDED, failure),
                    };
                    told.tell(window.as_deref_mut(), cx);
                    if let (Ok(added), Some(window)) = (answer, window) {
                        shell::with(window, cx, move |shell, window, cx| {
                            show(added, shell, window, cx);
                        });
                    }
                },
                window,
                cx,
            ),
            Err(failure) => warn(said(&failure), window, cx),
        },
        window,
        cx,
    );
}

fn add_project(
    machine: &Machine,
    dir: PathBuf,
    nook_toml: Option<Draft>,
) -> Result<AddedProject, Failure> {
    match machine.request(&Request::AddProject { dir, nook_toml })? {
        Response::ProjectAdded(added) => Ok(added),
        other => Err(unexpected(other).into()),
    }
}

/// Unless the person looks at something else by now.
fn show(added: AddedProject, shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    if shell.is_board_in_front() {
        shell.go_to(Scope::Project(added.project), window, cx);
    }
}

fn arrived(added: &AddedProject) -> Told {
    let name = &added.project;
    let how = match added.how {
        HowAdded::New => format!("Added {name}."),
        HowAdded::Again => format!("Added {name} again, with its tasks."),
        HowAdded::Already => format!("{name} is here already."),
    };
    match &added.nook_toml {
        Ok(NookToml::Created(path)) => {
            let path = one_line(&path.display().to_string());
            Told::done(format!("{how} Review {path} and commit it."))
        }
        Ok(_) => Told::done(how),
        Err(why) => Told::wrong(how, format!("But its nook.toml was not written: {why}.")),
    }
}

/// Shows the file that the repository would get, before anything is written.
struct NewProject {
    dir: PathBuf,
    file: ProposedFile,
    focus: FocusHandle,
    sending: Sending,
}

impl Sends for NewProject {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

impl NewProject {
    fn new(dir: PathBuf, file: ProposedFile, cx: &Context<Self>) -> Self {
        Self {
            dir,
            file,
            focus: cx.focus_handle(),
            sending: Sending::default(),
        }
    }

    fn add(&mut self, with_file: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        let draft = with_file.then(|| self.file.draft.clone());
        self.send(
            NOT_ADDED,
            move |machine| add_project(machine, dir, draft),
            arrived,
            |dialog, added, window, cx| {
                close_then(
                    dialog,
                    window,
                    cx,
                    move |was_in_front, shell, window, cx| {
                        if was_in_front {
                            show(added, shell, window, cx);
                        }
                    },
                );
            },
            window,
            cx,
        );
    }
}

impl Focusable for NewProject {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NewProject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sending.draw(cx);
        let theme = cx.theme().clone();
        let path = one_line(&self.file.path.display().to_string());
        let text = everything(&self.file.draft.text);
        let rows = text
            .lines()
            .map(|row| mono(row.to_owned(), 12., theme.body).min_h(px(17.)));
        let ground = if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        };
        let mut dialog = Dialog::new("Add a project")
            .child(strong(one_line(&self.dir.display().to_string()), 14., theme.ink).truncate())
            .child(words(
                "nook would write this file, which says what agents and gates do there. Nothing \
                 is committed.",
                14.,
                theme.body,
            ))
            .child(
                div()
                    .id("file")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(ground)
                    .child(mono(path, 11.5, theme.muted).pb(px(8.)))
                    .children(rows.collect::<Vec<_>>()),
            )
            .children(
                self.file
                    .draft
                    .copies()
                    .map(|copies| words(copies, 13., theme.body)),
            )
            .children((!self.file.draft.has_gate).then(|| words(NO_GATE, 13., theme.body)));
        dialog.width = 680.;
        dialog.problem.clone_from(&self.sending.problem);
        let without = button("without", "Add without it")
            .quiet()
            .disabled(self.sending.is_sent());
        let without =
            without.on_click(cx.listener(|view, _, window, cx| view.add(false, window, cx)));
        dialog.left = Some(without.into_any_element());
        let add = button("add", "Write it and add")
            .main(true)
            .disabled(self.sending.is_sent());
        let add = add.on_click(cx.listener(|view, _, window, cx| view.add(true, window, cx)));
        dialog.buttons = vec![cancel(), add];
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| {
                if view.sending.takes_enter(cx) {
                    view.add(true, window, cx);
                }
            }))
            .child(dialog.build(cx))
    }
}
