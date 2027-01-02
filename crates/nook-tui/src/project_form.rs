//! The dialogs about a project.
//!
//! They are no [`Form`](crate::form::Form), so that they can never send a request for a task. A
//! dialog stays open until the answer comes, so that a refusal is shown where the user decided.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use nook_client::text::one_line;
use nook_protocol::Error;
use nook_protocol::init::NookToml;
use nook_protocol::project::{DisplayName, Project, ProjectName};
use nook_protocol::protocol::{GroupName, ProjectGroup};
use nook_protocol::stop::Stop;
use nook_words::{said_by_daemon, say};

use crate::app::{App, Bottom};
use crate::asker::{Ask, File, Then, Want, Work};
use crate::field::Field;
use crate::group_form::GroupRow;
use crate::keys::{fill, in_the_list};
use crate::machine::{Machine, MachineGroup, MachineId, ProjectKey};
use crate::project_group::Entry;
use crate::space::{Space, Spaces};
use crate::text::{fit, fold, sentence};
use nook_client::ui_settings::KeyAction;

pub(crate) use nook_protocol::protocol::{AddedProject as Added, HowAdded as How};

use ratatui::crossterm::event::{KeyCode, KeyEvent};

/// Said where nothing fits.
pub(crate) fn path_hint() -> &'static str {
    say!("A path begins with / or ~.")
}

/// In columns, so that what follows the name of a folder is seen in 80 columns.
const SAID_NAME: usize = 35;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    /// Of this machine.
    Add(MachineId),
    /// Its name, its group, or both.
    Rename(ProjectKey),
    Remove(ProjectKey),
    Stop(ProjectKey),
    Start(ProjectKey),
    RenameGroup(MachineGroup),
    RemoveGroup(MachineGroup),
}

impl Change {
    pub(crate) fn machine(&self) -> MachineId {
        match self {
            Self::Add(machine) => *machine,
            Self::Rename(project)
            | Self::Remove(project)
            | Self::Stop(project)
            | Self::Start(project) => project.machine,
            Self::RenameGroup(group) | Self::RemoveGroup(group) => group.machine,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Changed {
    /// In the order they were added, each with its label. A label changes when another project with
    /// the same name comes or goes.
    pub(crate) projects: Vec<(Project, String)>,
    pub(crate) groups: Vec<ProjectGroup>,
    pub(crate) added: Option<Added>,
    pub(crate) is_renamed: bool,
    pub(crate) is_regrouped: bool,
    /// It lost its last project.
    pub(crate) removed_group: Option<GroupName>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Repository {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    /// With `~` for the home directory.
    pub(crate) shown: String,
    /// In the form that [`fold`] gives.
    searched: String,
}

impl Repository {
    fn new(path: PathBuf, home: Option<&Path>) -> Self {
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let shown = shown_path(&path, home);
        // A line break cannot be typed, so no search matches across the parts.
        let searched = fold(&format!("{name}\n{shown}\n{}", path.display()));
        Self {
            path,
            name,
            shown,
            searched,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    Found(usize),
    Typed,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ProjectForm {
    pub(crate) number: u64,
    pub(crate) change: Change,
    pub(crate) label: String,
    /// Where its repository is, as it is shown. For a group, the names of its projects.
    pub(crate) folder: String,
    pub(crate) group: Option<GroupRow>,
    /// The group that has no other project than this one.
    last_of: Option<GroupName>,
    pub(crate) stop: String,
    pub(crate) field: Field,
    first: String,
    pub(crate) error: Option<String>,
    pub(crate) sending: bool,
    /// Has why they were not found otherwise.
    pub(crate) found: Option<Result<Vec<Repository>, String>>,
    /// Until the user chooses, it is the path that was written, if there is one, and else the first
    /// row.
    at: Option<usize>,
    pub(crate) first_row: usize,
}

impl ProjectForm {
    fn new(number: u64, change: Change, field: Field) -> Self {
        let first = field.text().to_owned();
        Self {
            number,
            change,
            label: String::new(),
            folder: String::new(),
            group: None,
            last_of: None,
            stop: String::new(),
            field,
            first,
            error: None,
            sending: false,
            found: None,
            at: None,
            first_row: 0,
        }
    }

    fn about(
        number: u64,
        change: Change,
        (spaces, space): (&Spaces, &Space),
        home: Option<&Path>,
    ) -> Self {
        let mut field = Field::line();
        let mut group = None;
        if matches!(change, Change::Rename(_)) {
            field.insert(&space.display_name);
            group = Some(GroupRow::new(spaces, &space.project));
        }
        let stop = space.live.stop().map(stop_sentence);
        let mut form = Self {
            label: space.label.clone(),
            folder: shown_path(&space.folder, home),
            group,
            stop: stop.unwrap_or_default(),
            ..Self::new(number, change, field)
        };
        form.take_groups(spaces);
        form
    }

    pub(crate) fn take_groups(&mut self, spaces: &Spaces) {
        let (Change::Rename(project)
        | Change::Remove(project)
        | Change::Stop(project)
        | Change::Start(project)) = &self.change
        else {
            return;
        };
        let last_of = { spaces.group_of(project) }.filter(|group| group.members.len() == 1);
        self.last_of = last_of.map(|group| group.name.clone());
        if let Some(group) = &mut self.group {
            group.take_groups(spaces, project);
        }
    }

    /// The group that is gone after this, because it loses its last project.
    pub(crate) fn ends_group(&self) -> Option<&GroupName> {
        let leaves = match self.change {
            Change::Remove(_) => true,
            Change::Rename(_) => { self.group.as_ref() }.is_some_and(|it| it.change().is_some()),
            _ => false,
        };
        self.last_of.as_ref().filter(|_| leaves)
    }

    fn about_group(
        number: u64,
        change: Change,
        id: &MachineGroup,
        spaces: &Spaces,
    ) -> Option<Self> {
        let name = spaces.group(id)?.name.as_str();
        let is_renamed = matches!(change, Change::RenameGroup(_));
        let field = Field::line().with(if is_renamed { name } else { "" });
        let projects = spaces.spaces_of(&Entry::Group(id.clone()));
        let projects: Vec<_> = projects.iter().map(|space| space.label.as_str()).collect();
        Some(Self {
            label: name.to_owned(),
            folder: projects.join(", "),
            ..Self::new(number, change, field)
        })
    }

    /// Whether closing the dialog would lose something that the user wrote or chose.
    pub(crate) fn has_text(&self) -> bool {
        let group = self.group.as_ref();
        self.field.text() != self.first || group.is_some_and(|group| group.change().is_some())
    }

    fn is_path(&self) -> bool {
        is_path(self.field.text().trim())
    }

    /// The repositories that have what the user wrote, and then the path itself if that is what was
    /// written.
    pub(crate) fn rows(&self) -> Vec<Row> {
        let Some(Ok(found)) = &self.found else {
            return self.typed_row();
        };
        let wanted = fold(self.field.text().trim());
        let matching = found.iter().enumerate();
        let matching = matching.filter(|(_, repository)| repository.searched.contains(&wanted));
        let mut rows: Vec<Row> = matching.map(|(at, _)| Row::Found(at)).collect();
        rows.extend(self.typed_row());
        rows
    }

    fn typed_row(&self) -> Vec<Row> {
        if self.is_path() {
            vec![Row::Typed]
        } else {
            Vec::new()
        }
    }

    /// The name and the path. For the path that was written, they are the text as it was typed.
    pub(crate) fn texts(&self, row: Row) -> (&str, &str) {
        let found = match (&self.found, row) {
            (Some(Ok(found)), Row::Found(at)) => found.get(at),
            _ => None,
        };
        match found {
            Some(repository) => (&repository.name, &repository.shown),
            None => (name_of(self.field.text()), self.field.text().trim()),
        }
    }

    /// A path that was written is the one that `enter` takes, unless the user chose another row.
    pub(crate) fn at(&self, count: usize) -> usize {
        let last = count.saturating_sub(1);
        match self.at {
            Some(at) => at.min(last),
            None if self.is_path() => last,
            None => 0,
        }
    }

    pub(crate) fn choose(&mut self, at: usize) {
        self.at = Some(at);
    }

    fn step(&mut self, steps: isize) {
        let count = self.rows().len();
        let at = self.at(count).saturating_add_signed(steps);
        self.at = Some(at.min(count.saturating_sub(1)));
    }

    fn chosen(&self) -> Option<Row> {
        let rows = self.rows();
        rows.get(self.at(rows.len())).copied()
    }

    fn take_found(&mut self, found: Result<Vec<PathBuf>, String>, home: Option<&Path>) {
        self.found = Some(match found {
            Ok(folders) => Ok(folders
                .into_iter()
                .map(|folder| Repository::new(folder, home))
                .collect()),
            Err(error) => Err(sentence(&one_line(&error))),
        });
    }

    fn field_mut(&mut self) -> Option<&mut Field> {
        if self.open_group().is_some() {
            return self.open_group().map(|group| &mut group.find);
        }
        match self.change {
            Change::Add(_) | Change::Rename(_) | Change::Stop(_) | Change::RenameGroup(_) => {
                Some(&mut self.field)
            }
            Change::Remove(_) | Change::Start(_) | Change::RemoveGroup(_) => None,
        }
    }

    fn typed(&mut self) {
        self.at = None;
        self.first_row = 0;
        self.error = None;
        if let Some(group) = self.open_group() {
            group.typed();
        }
    }

    /// `None` unless the row has the keys.
    pub(crate) fn open_group(&mut self) -> Option<&mut GroupRow> {
        self.group.as_mut().filter(|group| group.has_keys)
    }

    fn step_list(&mut self, steps: isize) {
        if matches!(self.change, Change::Add(_)) {
            self.step(steps);
        } else if let Some(group) = self.open_group() {
            group.step(steps);
        }
    }

    fn new_name<T: FromStr<Err = Error>>(&self) -> Result<Option<T>, String> {
        if self.field.text() == self.first {
            return Ok(None);
        }
        let name = self.field.text().parse().map(Some);
        name.map_err(|error: Error| sentence(&one_line(&error.to_string())))
    }
}

fn is_path(text: &str) -> bool {
    text == "~" || text.starts_with("~/") || text.starts_with('/')
}

/// `~` is the home directory. A path that is not absolute is refused.
fn path_of(text: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let text = text.trim();
    let in_home = text
        .strip_prefix('~')
        .filter(|rest| rest.is_empty() || rest.starts_with('/'));
    if let Some(rest) = in_home {
        let home = home.ok_or(say!(
            "The home directory is not known. Write the whole path."
        ))?;
        return Ok(home.join(rest.trim_start_matches('/')));
    }
    if text.starts_with('/') {
        Ok(PathBuf::from(text))
    } else {
        Err(path_hint().to_owned())
    }
}

/// Has `~` for the home directory.
pub(crate) fn shown_path(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

pub(crate) fn stop_sentence(stop: &Stop) -> String {
    sentence(&one_line(&stop.to_string()))
}

pub(crate) fn name_of(text: &str) -> &str {
    text.trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

impl App {
    pub(crate) fn has_dialog(&self) -> bool {
        self.form.is_some() || self.project_form.is_some() || self.new_project.is_some()
    }

    /// For the repository in which the user started the UI. Also says which keys add it.
    pub(crate) fn started_in_unregistered(&mut self, machine: MachineId, folder: PathBuf) {
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        let name = fit(&one_line(&name.to_string_lossy()), SAID_NAME);
        let keys = if self.list_has_keys() {
            fill(&self.keys(), say!("<add_project> adds it."))
        } else {
            in_the_list(&self.keys(), KeyAction::AddProject, say!("adds it."))
        };
        self.bottom = Bottom::Message(nook_words::sentences([
            say!("{name} is not in nook.", name),
            keys,
        ]));
        self.machines[machine].started_in = Some(folder);
    }

    /// Opens the dialog that adds a project, or the one about the project of `change`.
    pub(crate) fn open_project_form(&mut self, change: Change) {
        let number = self.next_number();
        let machine = change.machine();
        let on = &self.machines[machine];
        let form = match &change {
            Change::Add(_) => {
                self.asks.push(Ask {
                    want: Want::Repositories {
                        machine,
                        first: on.started_in.clone(),
                    },
                    then: Then::Repositories { form: number },
                });
                ProjectForm::new(number, change, Field::line())
            }
            Change::Rename(project)
            | Change::Remove(project)
            | Change::Stop(project)
            | Change::Start(project) => {
                let Some(space) = self.spaces.by_project(project) else {
                    return;
                };
                let space = (&self.spaces, space);
                ProjectForm::about(number, change, space, on.home.as_deref())
            }
            Change::RenameGroup(id) | Change::RemoveGroup(id) => {
                let form = ProjectForm::about_group(number, change.clone(), id, &self.spaces);
                let Some(form) = form else {
                    return;
                };
                form
            }
        };
        self.project_form = Some(Box::new(form));
        self.bottom = Bottom::Keys;
    }

    pub(crate) fn project_form_key(&mut self, key: KeyEvent) {
        let Some(mut form) = self.project_form.take() else {
            return;
        };
        match key.code {
            KeyCode::Esc => return,
            KeyCode::Enter if key.modifiers.is_empty() => {
                if self.confirm_project_form(&mut form) {
                    return;
                }
            }
            _ if form.sending => {}
            KeyCode::Down => form.step_list(1),
            KeyCode::Up => form.step_list(-1),
            KeyCode::Tab | KeyCode::BackTab => {
                if let Some(group) = &mut form.group {
                    group.has_keys = !group.has_keys;
                }
            }
            _ => {
                if let Some(field) = form.field_mut() {
                    let before = field.text().to_owned();
                    field.key(key);
                    if before != field.text() {
                        form.typed();
                    }
                }
            }
        }
        self.project_form = Some(form);
    }

    /// Only what the user has to fill in is checked here. Returns whether the dialog is done, so
    /// that it closes.
    fn confirm_project_form(&mut self, form: &mut ProjectForm) -> bool {
        if form.sending {
            return false;
        }
        // All projects of a group have the same daemon.
        let asked = match &form.change {
            Change::Add(_) => None,
            Change::Rename(project)
            | Change::Remove(project)
            | Change::Stop(project)
            | Change::Start(project) => Some(project),
            Change::RenameGroup(group) | Change::RemoveGroup(group) => {
                let group = Entry::Group(group.clone());
                let members = self.spaces.spaces_of(&group);
                members.first().map(|space| &space.project)
            }
        };
        let ready = asked.map_or(Ok(()), |it| self.ensure_same_version(it));
        let work = match form.change.clone() {
            Change::Add(machine) => self.work_to_add(machine, form),
            Change::Rename(project) => {
                let group = form.group.as_ref().and_then(GroupRow::change);
                match form.new_name::<DisplayName>() {
                    Ok(None) if group.is_none() => return true,
                    name => name.and_then(|name| {
                        ready?;
                        Ok(Work::Arrange(project, name, group))
                    }),
                }
            }
            Change::RenameGroup(group) => match form.new_name() {
                Ok(None) => return true,
                Ok(Some(name)) => ready.map(|()| Work::RenameGroup(group, name)),
                Err(error) => Err(error),
            },
            Change::RemoveGroup(group) => ready.map(|()| Work::RemoveGroup(group)),
            Change::Remove(project) => ready.map(|()| Work::Remove(project)),
            Change::Stop(project) => {
                let reason = form.field.text().to_owned();
                ready.map(|()| Work::Stop(project, reason))
            }
            Change::Start(project) => ready.map(|()| Work::Start(project)),
        };
        match work {
            Ok(work) => {
                form.error = None;
                form.sending = true;
                self.asked_about.insert(form.number, form.label.clone());
                let then = Then::Project {
                    form: form.number,
                    change: work.change(),
                };
                self.asks.push(Ask {
                    want: Want::Projects(work),
                    then,
                });
            }
            Err(error) => form.error = Some(error),
        }
        false
    }

    /// Registers it only after the user has seen the `nook.toml` that it gets.
    fn work_to_add(&self, machine: MachineId, form: &ProjectForm) -> Result<Work, String> {
        let found = match &form.found {
            Some(Ok(found)) => found.as_slice(),
            _ => &[],
        };
        let path = match form.chosen() {
            Some(Row::Found(at)) => found.get(at).map(|repository| repository.path.clone()),
            Some(Row::Typed) => {
                let home = self.machines[machine].home.as_deref();
                Some(path_of(form.field.text(), home)?)
            }
            None => None,
        };
        path.map(|path| Work::Add(machine, path, File::Show(None)))
            .ok_or_else(|| nook_words::sentences([say!("Nothing is chosen."), path_hint()]))
    }

    pub(crate) fn paste_into_project_form(&mut self, pasted: &str) {
        if let Some(form) = self.project_form.as_mut().filter(|form| !form.sending)
            && let Some(field) = form.field_mut()
        {
            field.insert(pasted);
            form.typed();
        }
    }

    pub(crate) fn choose_group_row(&mut self, has_keys: bool) {
        let form = self.project_form.as_mut().filter(|form| !form.sending);
        if let Some(group) = form.and_then(|form| form.group.as_mut()) {
            group.has_keys = has_keys;
        }
    }

    /// A click on a repository adds it, unless the daemon has not answered yet. One on a group only
    /// chooses it, because the name can be changed too.
    pub(crate) fn pick_project(&mut self, at: usize) {
        if let Some(mut form) = self.project_form.take() {
            let sending = form.sending;
            if let Some(group) = form.open_group().filter(|_| !sending) {
                group.pick(at);
            }
            if sending || form.group.is_some() {
                self.project_form = Some(form);
                return;
            }
            form.choose(at);
            if !self.confirm_project_form(&mut form) {
                self.project_form = Some(form);
            }
        }
    }

    pub(crate) fn scroll_project_form(&mut self, steps: isize) {
        if let Some(form) = &mut self.project_form {
            form.step_list(steps);
        }
    }

    /// Only if the dialog `form` is still open.
    pub(crate) fn repositories_found(&mut self, form: u64, found: Result<Vec<PathBuf>, String>) {
        if let Some(open) = self
            .project_form
            .as_mut()
            .filter(|open| open.number == form)
        {
            let home = self.machines[open.change.machine()].home.as_deref();
            open.take_found(found, home);
        }
    }

    /// If the dialog `form` is still open, it closes and the keys go where the change leads them.
    /// If it was closed meanwhile, the change is told at the bottom, and the keys stay where they
    /// are. After a new `nook.toml` was written, its dialog goes on.
    pub(crate) fn project_changed(
        &mut self,
        form: u64,
        change: &Change,
        result: Result<Changed, String>,
    ) {
        let asked_about = self.asked_about.remove(&form);
        let mut new = self.new_project.take_if(|open| open.number == form);
        let old = self.project_form.as_ref();
        let is_open = new.is_some() || old.is_some_and(|open| open.number == form);
        let done = match result {
            Ok(done) => done,
            Err(error) if is_open => {
                let error = sentence(&one_line(&error));
                if let Some(mut new) = new {
                    new.refused(error);
                    self.new_project = Some(new);
                } else if let Some(open) = &mut self.project_form {
                    open.sending = false;
                    open.error = Some(error);
                }
                return;
            }
            Err(error) => {
                let what = self.not_done(change);
                self.tell(Bottom::Wrong(format!("{what}: {}", one_line(&error))));
                return;
            }
        };
        // The list of the projects can have come first, without the one that is gone.
        let label = asked_about.unwrap_or_else(|| match change {
            Change::Rename(project)
            | Change::Remove(project)
            | Change::Stop(project)
            | Change::Start(project) => self.label_of(project),
            Change::RemoveGroup(id) => self.name_of_group(id),
            Change::Add(_) | Change::RenameGroup(_) => String::new(),
        });
        if is_open {
            self.project_form = None;
        }
        let machine = change.machine();
        self.fit_spaces(machine, &done.projects, &done.groups);
        let gone = done.removed_group.as_ref();
        let gone = gone.map(|group| {
            say!(
                "The group {group} had no other project and is gone.",
                group = quoted(group)
            )
        });
        let and_gone =
            |said: String| nook_words::sentences([Some(said), gone].into_iter().flatten());
        let said = match (change, &done.added) {
            (Change::Add(_), Some(added)) => {
                if is_open {
                    let name = added.project.clone();
                    self.show(&ProjectKey { machine, name });
                    self.give_the_board_the_keys();
                }
                let start = added_as(added, &done.projects);
                if let Ok(NookToml::Created(_)) = &added.nook_toml
                    && let Some(mut new) = new.take()
                {
                    new.written(start);
                    self.new_project = Some(new);
                    return;
                }
                said_about_adding(added, &start, &self.machines[machine].machine)
            }
            (Change::Rename(project), _) => {
                Bottom::done(and_gone(arranged_as(&project.name, &label, &done)))
            }
            (Change::RenameGroup(id), _) => Bottom::done(match self.spaces.group(id) {
                Some(group) => say!(
                    "The group is now called {name}.",
                    name = quoted(&group.name)
                ),
                None => say!("The group was renamed, and is gone meanwhile.").to_owned(),
            }),
            (Change::RemoveGroup(_), _) => Bottom::done(say!(
                "Removed the group “{name}”. Its projects stay in nook.",
                name = fit(&label, SAID_NAME)
            )),
            (Change::Remove(_), _) => {
                let said = say!(
                    "Removed {label} from nook. Its repository is as it was.",
                    label
                );
                Bottom::done(and_gone(said))
            }
            (Change::Stop(_), _) => Bottom::done(say!("Stopped {label}.", label)),
            (Change::Start(_), _) => Bottom::done(say!("Started {label}.", label)),
            (Change::Add(_), None) => return,
        };
        self.tell(said);
    }

    fn not_done(&self, change: &Change) -> String {
        match change {
            Change::Add(_) => say!("No project was added").to_owned(),
            Change::Rename(project) => {
                say!("{name} was not changed", name = self.label_of(project))
            }
            Change::RenameGroup(_) => say!("The group was not renamed").to_owned(),
            Change::RemoveGroup(_) => say!("The group was not removed").to_owned(),
            Change::Remove(project) => {
                say!("{name} was not removed", name = self.label_of(project))
            }
            Change::Stop(project) => say!("{name} was not stopped", name = self.label_of(project)),
            Change::Start(project) => say!("{name} was not started", name = self.label_of(project)),
        }
    }

    fn label_of(&self, project: &ProjectKey) -> String {
        let space = self.spaces.by_project(project);
        space.map_or_else(|| project.name.to_string(), |space| space.label.clone())
    }

    fn name_of_group(&self, id: &MachineGroup) -> String {
        let group = self.spaces.group(id);
        group.map_or_else(|| id.id.to_string(), |group| group.name.to_string())
    }
}

pub(crate) fn quoted(group: &GroupName) -> String {
    format!("“{}”", fit(group.as_str(), SAID_NAME))
}

fn arranged_as(project: &ProjectName, label: &str, done: &Changed) -> String {
    let mut said = Vec::new();
    if done.is_renamed {
        let mut projects = done.projects.iter();
        let found = projects.find(|(other, _)| other.name == *project);
        let name = found.map_or(label, |(other, _)| other.display_name.as_str());
        said.push(say!("The project is now called {name}.", name));
    }
    if done.is_regrouped {
        let mut groups = done.groups.iter();
        let group = groups.find(|group| group.projects.contains(project));
        let group = group.map(|group| quoted(&group.name));
        said.push(match (group, done.is_renamed) {
            (Some(group), true) => say!("It is in the group {group} now.", group),
            (None, true) => say!("It is in no group now.").to_owned(),
            (Some(group), false) => say!("{label} is in the group {group} now.", label, group),
            (None, false) => say!("{label} is in no group now.", label),
        });
    }
    nook_words::sentences(said)
}

fn added_as(added: &Added, projects: &[(Project, String)]) -> String {
    let found = projects
        .iter()
        .find(|(project, _)| project.name == added.project);
    let label = found.map_or_else(|| added.project.to_string(), |(_, label)| label.clone());
    match added.how {
        How::New => say!("Added {label}.", label),
        How::Again => say!("Added {label} again. Its tasks are back.", label),
        How::Already => say!("{label} is already in the list.", label),
    }
}

/// Begins with `start`.
fn said_about_adding(added: &Added, start: &str, machine: &Machine) -> Bottom {
    match &added.nook_toml {
        Ok(NookToml::Declined) => {
            let how = machine.commands_in(say!("It has no nook.toml. `nook init` creates one."));
            Bottom::Message(nook_words::sentences([start, &*how]))
        }
        Ok(NookToml::Created(_)) => Bottom::Message(nook_words::sentences([
            start,
            say!(
                "Review nook.toml and commit it to the default branch. nook reads it only from there."
            ),
        ])),
        Ok(_) if !added.kind_hints.is_empty() => {
            let hints = added.kind_hints.iter().map(|hint| said_by_daemon(hint));
            let hints = hints.collect::<Vec<_>>().join("; ");
            Bottom::Message(nook_words::sentences([
                start,
                &*say!("Note: {hints}.", hints),
            ]))
        }
        Ok(NookToml::Kept(_) | NookToml::NotNeeded) => Bottom::done(start.to_owned()),
        Err(error) => {
            let why = one_line(&said_by_daemon(error));
            let failed = say!("Writing nook.toml failed: {why}", why);
            Bottom::Wrong(nook_words::sentences([start, &*failed]))
        }
    }
}

#[cfg(test)]
mod tests;
