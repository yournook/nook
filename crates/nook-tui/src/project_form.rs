//! The dialogs that add, rename, remove, stop, and start a project, which the list of
//! projects opens.
//!
//! They are not about a task, so they are not [`Form`](crate::form::Form): what is
//! here can never send a request for a task. Like those, a dialog stays open until
//! the answer comes, so that a refusal is shown where the user decided.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use nook_client::text::one_line;
use nook_core::Error;
use nook_core::init::NookToml;
use nook_core::project::{DisplayName, Project, ProjectName};
pub(crate) use nook_core::protocol::{AddedProject as Added, HowAdded as How};
use nook_core::protocol::{GroupId, GroupName, ProjectGroup};
use nook_core::stop::Stop;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, Bottom};
use crate::asker::{Ask, File, Then, Want, Work};
use crate::details::disk::Question;
use crate::field::Field;
use crate::form::sentence;
use crate::group_form::GroupRow;
use crate::machine::Machine;
use crate::project_group::Entry;
use crate::space::{Space, Spaces};
use crate::text::{fit, fold};

pub(crate) mod disk;

/// What a path begins with, which is said where nothing fits.
pub(crate) const PATH_HINT: &str = "A path begins with / or ~.";

/// How many columns of a message are for the name of a folder, so that what follows
/// it is seen in 80 columns.
const SAID_NAME: usize = 40;

/// What a dialog about a project or a group is for, and which one it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Add,
    /// Its name, its group, or both.
    Rename(ProjectName),
    Remove(ProjectName),
    Stop(ProjectName),
    Start(ProjectName),
    RenameGroup(GroupId),
    RemoveGroup(GroupId),
}

/// What the registry has after a change.
#[derive(Debug, Default)]
pub(crate) struct Changed {
    /// The projects in the order they were added, each with its label. A label
    /// changes when another project with the same name comes or goes.
    pub(crate) projects: Vec<(Project, String)>,
    pub(crate) groups: Vec<ProjectGroup>,
    /// What was done, if a repository was added.
    pub(crate) added: Option<Added>,
    /// Whether the project has another name now.
    pub(crate) is_renamed: bool,
    /// Whether the project is in another group now, or in none anymore.
    pub(crate) is_regrouped: bool,
    /// The group that lost its last project and is gone.
    pub(crate) removed_group: Option<GroupName>,
}

/// A Git repository that the dialog offers.
#[derive(Debug)]
pub(crate) struct Repository {
    pub(crate) path: PathBuf,
    /// The name of its folder.
    pub(crate) name: String,
    /// Its path as it is shown, with `~` for the home directory.
    pub(crate) shown: String,
    /// What a search looks in, in the form that [`fold`] gives.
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

/// A row of the list of repositories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    /// The repository at this place among those that were found.
    Found(usize),
    /// The path that the user wrote.
    Typed,
}

/// A dialog about a project.
#[derive(Debug)]
pub(crate) struct ProjectForm {
    /// Which dialog an answer belongs to.
    pub(crate) number: u64,
    pub(crate) change: Change,
    /// The name of the project for a person, for a dialog about one.
    pub(crate) label: String,
    /// Where its repository is, as it is shown. For a group, the names of its projects.
    pub(crate) folder: String,
    /// The group of the project, in the dialog that changes it.
    pub(crate) group: Option<GroupRow>,
    /// What its worktrees take on the disk, once the daemon has said it for that dialog.
    pub(crate) disk: Option<disk::Said>,
    /// When the daemon was asked last for that.
    disk_asked: Option<Question>,
    /// Who stopped it and why, if it was stopped when the dialog was opened.
    pub(crate) stop: String,
    /// What the user looks for, or the name or the reason that the user writes.
    pub(crate) field: Field,
    /// What was in the field before the user wrote anything.
    first: String,
    pub(crate) error: Option<String>,
    /// Whether the thread that does it was asked and has not answered.
    pub(crate) sending: bool,
    /// The repositories once they were found, or why they were not.
    pub(crate) found: Option<Result<Vec<Repository>, String>>,
    /// The chosen row. Until the user chooses, it is the path that was written, if
    /// there is one, and else the first row.
    at: Option<usize>,
    /// The first row that is shown.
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
            disk: None,
            disk_asked: None,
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

    /// The dialog about the project of `space`, which is one of `spaces`.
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
        Self {
            label: space.label.clone(),
            folder: shown_path(&space.folder, home),
            group,
            stop: space.live.stop().map_or_else(String::new, stop_sentence),
            ..Self::new(number, change, field)
        }
    }

    /// The dialog about the group `id`, if there is one.
    fn about_group(number: u64, change: Change, id: &GroupId, spaces: &Spaces) -> Option<Self> {
        let name = spaces.group(id)?.name.as_str();
        let mut field = Field::line();
        if matches!(change, Change::RenameGroup(_)) {
            field.insert(name);
        }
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

    /// Whether what the user wrote is a path.
    fn is_path(&self) -> bool {
        is_path(self.field.text().trim())
    }

    /// The rows of the list: the repositories that have what the user wrote, and
    /// then the path itself if that is what was written.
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

    /// The name and the path that `row` shows. For the path that was written, they
    /// are the text as it was typed.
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

    /// The place of the chosen row among `count` rows. A path that was written is
    /// the one that `enter` takes, unless the user chose another row.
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

    /// Moves the choice by `steps`. It stops at the ends.
    fn step(&mut self, steps: isize) {
        let count = self.rows().len();
        let at = self.at(count).saturating_add_signed(steps);
        self.at = Some(at.min(count.saturating_sub(1)));
    }

    /// What is chosen, if there is a row.
    fn chosen(&self) -> Option<Row> {
        let rows = self.rows();
        rows.get(self.at(rows.len())).copied()
    }

    /// Takes in the folders that were found.
    fn take_found(&mut self, found: Result<Vec<PathBuf>, String>, home: Option<&Path>) {
        self.found = Some(match found {
            Ok(folders) => Ok(folders
                .into_iter()
                .map(|folder| Repository::new(folder, home))
                .collect()),
            Err(error) => Err(sentence(&one_line(&error))),
        });
    }

    /// The field that has the keys, if the dialog has one.
    fn field_mut(&mut self) -> Option<&mut Field> {
        if self.open_group().is_some() {
            return self.open_group().map(|group| &mut group.find);
        }
        match self.change {
            Change::Add | Change::Rename(_) | Change::Stop(_) | Change::RenameGroup(_) => {
                Some(&mut self.field)
            }
            Change::Remove(_) | Change::Start(_) | Change::RemoveGroup(_) => None,
        }
    }

    /// What was typed, which changes what the rows are.
    fn typed(&mut self) {
        self.at = None;
        self.first_row = 0;
        self.error = None;
        if let Some(group) = self.open_group() {
            group.typed();
        }
    }

    /// The row of the group while it has the keys, so that its list is open.
    pub(crate) fn open_group(&mut self) -> Option<&mut GroupRow> {
        self.group.as_mut().filter(|group| group.has_keys)
    }

    /// Moves the choice in the list of the dialog, if it has one that is open.
    fn step_list(&mut self, steps: isize) {
        if self.change == Change::Add {
            self.step(steps);
        } else if let Some(group) = self.open_group() {
            group.step(steps);
        }
    }

    /// The name that the user wrote, if it is another one.
    fn new_name<T: FromStr<Err = Error>>(&self) -> Result<Option<T>, String> {
        if self.field.text() == self.first {
            return Ok(None);
        }
        let name = self.field.text().parse().map(Some);
        name.map_err(|error: Error| sentence(&one_line(&error.to_string())))
    }
}

/// Whether `text` is an absolute path, or one that begins in the home directory.
fn is_path(text: &str) -> bool {
    text == "~" || text.starts_with("~/") || text.starts_with('/')
}

/// The folder that `text` names, with `~` made the home directory. A path that is
/// not absolute is refused.
fn path_of(text: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let text = text.trim();
    let in_home = text
        .strip_prefix('~')
        .filter(|rest| rest.is_empty() || rest.starts_with('/'));
    if let Some(rest) = in_home {
        let home = home.ok_or("The home directory is not known. Write the whole path.")?;
        return Ok(home.join(rest.trim_start_matches('/')));
    }
    if text.starts_with('/') {
        Ok(PathBuf::from(text))
    } else {
        Err(PATH_HINT.to_owned())
    }
}

/// `path` with `~` for the home directory, if it is in it.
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

/// That the project is stopped, by whom, and why, without the full stop.
pub(crate) fn stop_sentence(stop: &Stop) -> String {
    sentence(&one_line(&stop.to_string()))
}

/// The name of the folder that a path written by the user ends with.
pub(crate) fn name_of(text: &str) -> &str {
    text.trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

impl App {
    /// Whether a dialog covers the screen and takes the keys, the paste, and the
    /// mouse: one that asks before something is done to a task, or one about a
    /// project.
    pub(crate) fn has_dialog(&self) -> bool {
        self.form.is_some()
            || self.behind.is_some()
            || self.project_form.is_some()
            || self.new_project.is_some()
    }

    /// Says that the repository in `folder`, where the user started the UI, is not
    /// registered, and which keys add it.
    pub(crate) fn started_in_unregistered(&mut self, folder: PathBuf) {
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        let name = fit(&one_line(&name.to_string_lossy()), SAID_NAME);
        let keys = if self.list_has_keys() {
            "n"
        } else {
            "w and then n"
        };
        self.bottom = Bottom::Message(format!("{name} is not in nook. {keys} adds it."));
        self.started_in = Some(folder);
    }

    /// Opens the dialog that adds a project, or the one about the project of `change`.
    pub(crate) fn open_project_form(&mut self, change: Change) {
        let number = self.next_number();
        let form = match &change {
            Change::Add => {
                self.asks.push(Ask {
                    want: Want::Repositories {
                        first: self.started_in.clone(),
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
                ProjectForm::about(number, change, space, self.home.as_deref())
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
        self.follow_project_disk();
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

    /// Asks the thread that does what the dialog is about. Only what the user has
    /// to fill in is checked here. Returns whether the dialog is done, so that it
    /// closes.
    fn confirm_project_form(&mut self, form: &mut ProjectForm) -> bool {
        if form.sending {
            return false;
        }
        let work = match form.change.clone() {
            Change::Add => self.work_to_add(form),
            Change::Rename(project) => {
                let group = form.group.as_ref().and_then(GroupRow::change);
                match form.new_name::<DisplayName>() {
                    Ok(None) if group.is_none() => return true,
                    name => name.and_then(|name| {
                        self.ensure_same_version()?;
                        Ok(Work::Arrange(project, name, group))
                    }),
                }
            }
            Change::RenameGroup(group) => match form.new_name() {
                Ok(None) => return true,
                Ok(Some(name)) => {
                    let ready = self.ensure_same_version();
                    ready.map(|()| Work::RenameGroup(group, name))
                }
                Err(error) => Err(error),
            },
            Change::RemoveGroup(group) => {
                let ready = self.ensure_same_version();
                ready.map(|()| Work::RemoveGroup(group))
            }
            Change::Remove(project) => self.ensure_same_version().map(|()| Work::Remove(project)),
            Change::Stop(project) => {
                let reason = form.field.text().to_owned();
                self.ensure_same_version()
                    .map(|()| Work::Stop(project, reason))
            }
            Change::Start(project) => self.ensure_same_version().map(|()| Work::Start(project)),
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

    /// Registers the chosen repository, after the user has seen the `nook.toml` that it gets.
    fn work_to_add(&self, form: &ProjectForm) -> Result<Work, String> {
        let found = match &form.found {
            Some(Ok(found)) => found.as_slice(),
            _ => &[],
        };
        let path = match form.chosen() {
            Some(Row::Found(at)) => found.get(at).map(|repository| repository.path.clone()),
            Some(Row::Typed) => Some(path_of(form.field.text(), self.home.as_deref())?),
            None => None,
        };
        path.map(|path| Work::Add(path, File::Show(None)))
            .ok_or_else(|| format!("Nothing is chosen. {PATH_HINT}"))
    }

    /// Pasted text goes into the field of the dialog.
    pub(crate) fn paste_into_project_form(&mut self, pasted: &str) {
        if let Some(form) = self.project_form.as_mut().filter(|form| !form.sending)
            && let Some(field) = form.field_mut()
        {
            field.insert(pasted);
            form.typed();
        }
    }

    /// Gives the keys to the group of the project, or else to its name.
    pub(crate) fn choose_group_row(&mut self, has_keys: bool) {
        let form = self.project_form.as_mut().filter(|form| !form.sending);
        if let Some(group) = form.and_then(|form| form.group.as_mut()) {
            group.has_keys = has_keys;
        }
    }

    /// A click on a repository chooses it and adds it, unless the daemon has not
    /// answered yet. One on a group only chooses it, because the name can be changed too.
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

    /// The wheel moves in the list of the dialog.
    pub(crate) fn scroll_project_form(&mut self, steps: isize) {
        if let Some(form) = &mut self.project_form {
            form.step_list(steps);
        }
    }

    /// Takes in the folders that were found for the dialog `form`, if it is still
    /// open.
    pub(crate) fn repositories_found(&mut self, form: u64, found: Result<Vec<PathBuf>, String>) {
        let home = self.home.clone();
        if let Some(open) = self
            .project_form
            .as_mut()
            .filter(|open| open.number == form)
        {
            open.take_found(found, home.as_deref());
        }
    }

    /// Takes in what was done to the projects, or why it was not. If the dialog
    /// `form` is still open, it closes and the keys go where the change leads them.
    /// If it was closed meanwhile, the change is told at the bottom, and the keys
    /// stay where they are. After a new `nook.toml` was written, its dialog goes on.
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
            Change::Add | Change::RenameGroup(_) => String::new(),
        });
        if is_open {
            self.project_form = None;
        }
        self.fit_spaces(&done.projects, &done.groups);
        let gone = done.removed_group.as_ref();
        let gone = gone.map_or_else(String::new, |group| {
            format!(
                " The group {} had no other project and is gone.",
                quoted(group)
            )
        });
        let said = match (change, &done.added) {
            (Change::Add, Some(added)) => {
                if is_open {
                    self.show(&added.project);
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
                said_about_adding(added, &start, &self.machine)
            }
            (Change::Rename(project), _) => {
                Bottom::done(format!("{}{gone}", arranged_as(project, &label, &done)))
            }
            (Change::RenameGroup(id), _) => Bottom::done(match self.spaces.group(id) {
                Some(group) => format!("The group is now called {}.", quoted(&group.name)),
                None => "The group was renamed, and is gone meanwhile.".to_owned(),
            }),
            (Change::RemoveGroup(_), _) => Bottom::done(format!(
                "Removed the group “{}”. Its projects stay in nook.",
                fit(&label, SAID_NAME)
            )),
            (Change::Remove(_), _) => Bottom::done(format!(
                "Removed {label} from nook. Its repository is as it was.{gone}"
            )),
            (Change::Stop(_), _) => Bottom::done(format!("Stopped {label}.")),
            (Change::Start(_), _) => Bottom::done(format!("Started {label}.")),
            (Change::Add, None) => return,
        };
        self.tell(said);
    }

    /// What is said when `change` was not done.
    fn not_done(&self, change: &Change) -> String {
        match change {
            Change::Add => "No project was added".to_owned(),
            Change::Rename(project) => format!("{} was not changed", self.label_of(project)),
            Change::RenameGroup(_) => "The group was not renamed".to_owned(),
            Change::RemoveGroup(_) => "The group was not removed".to_owned(),
            Change::Remove(project) => format!("{} was not removed", self.label_of(project)),
            Change::Stop(project) => format!("{} was not stopped", self.label_of(project)),
            Change::Start(project) => format!("{} was not started", self.label_of(project)),
        }
    }

    /// The name of `project` for a person.
    fn label_of(&self, project: &ProjectName) -> String {
        let space = self.spaces.by_project(project);
        space.map_or_else(|| project.to_string(), |space| space.label.clone())
    }

    /// The name of the group `id`, or its internal one if it is gone.
    fn name_of_group(&self, id: &GroupId) -> String {
        let group = self.spaces.group(id);
        group.map_or_else(|| id.to_string(), |group| group.name.to_string())
    }
}

/// The name of a group as a message has it, so that what follows it is seen.
fn quoted(group: &GroupName) -> String {
    format!("“{}”", fit(group.as_str(), SAID_NAME))
}

/// Says what became of `project`, which was called `label`.
fn arranged_as(project: &ProjectName, label: &str, done: &Changed) -> String {
    let mut said = Vec::new();
    if done.is_renamed {
        let mut projects = done.projects.iter();
        let found = projects.find(|(other, _)| other.name == *project);
        let name = found.map_or(label, |(other, _)| other.display_name.as_str());
        said.push(format!("The project is now called {name}."));
    }
    if done.is_regrouped {
        let it = if done.is_renamed { "It" } else { label };
        let mut groups = done.groups.iter();
        let group = groups.find(|group| group.projects.contains(project));
        said.push(match group {
            Some(group) => format!("{it} is in the group {} now.", quoted(&group.name)),
            None => format!("{it} is in no group now."),
        });
    }
    said.join(" ")
}

/// Says how a repository came to be in the list.
fn added_as(added: &Added, projects: &[(Project, String)]) -> String {
    let found = projects
        .iter()
        .find(|(project, _)| project.name == added.project);
    let label = found.map_or_else(|| added.project.to_string(), |(_, label)| label.clone());
    match added.how {
        How::New => format!("Added {label}."),
        How::Again => format!("Added {label} again. Its tasks are back."),
        How::Already => format!("{label} is already in the list."),
    }
}

/// What is said after a repository was registered, after `start`.
fn said_about_adding(added: &Added, start: &str, machine: &Machine) -> Bottom {
    match &added.nook_toml {
        Ok(NookToml::Declined) => {
            let how = machine.commands_in("`nook init` creates one.");
            Bottom::Message(format!("{start} It has no nook.toml. {how}"))
        }
        Ok(NookToml::Created(_)) => Bottom::Message(format!(
            "{start} Review nook.toml and commit it to the default branch. \
             Nook reads it only from there."
        )),
        Ok(_) if !added.kind_hints.is_empty() => {
            Bottom::Message(format!("{start} Note: {}.", added.kind_hints.join("; ")))
        }
        Ok(NookToml::Kept(_) | NookToml::NotNeeded) => Bottom::done(start.to_owned()),
        Err(error) => Bottom::Wrong(format!(
            "{start} Writing nook.toml failed: {}",
            one_line(error)
        )),
    }
}

#[cfg(test)]
mod tests {
    use crate::fixtures::answers::Asked;
    use crate::ui::Does;
    use std::path::{Path, PathBuf};

    use nook_core::init::NookToml;
    use nook_core::project::{DisplayName, Project};
    use nook_core::protocol::{Response, Snapshot};
    use nook_core::task::TaskState;
    use ratatui::crossterm::event::{KeyCode, MouseEventKind};

    use super::{Added, Change, Changed, How, PATH_HINT, ProjectForm, Row, name_of, path_of};
    use crate::app::{App, Bottom, Update};
    use crate::asker::{Ask, File, Work};
    use crate::fixtures::*;
    use crate::project_group::Entry;
    use crate::theme::Scheme;

    /// That the repository in `folder` is added once its `nook.toml` was shown.
    fn wanted(folder: PathBuf) -> Work {
        Work::Add(folder, File::Show(None))
    }

    fn erase(app: &mut App, count: usize) {
        for _ in 0..count {
            press(app, KeyCode::Backspace);
        }
    }

    fn shown(app: &App) -> &str {
        app.spaces.shown().project.as_str()
    }

    fn form(app: &App) -> &ProjectForm {
        app.project_form.as_ref().expect("a dialog is open")
    }

    /// The list has the keys and `n` opened the dialog that adds a project, which
    /// found the repositories of the design.
    fn adding() -> App {
        let mut app = managing(Scheme::Plain);
        type_keys(&mut app, "wn");
        let Some((form, Asked::Repositories)) = app.asks.pop().map(answers::asked) else {
            panic!("the repositories were not asked for");
        };
        app.answered(answers::repositories(form, Ok(repositories())));
        app
    }

    /// The list has the keys on the shown project, and `key` opened its dialog.
    fn about(key: char) -> App {
        let mut app = managing(Scheme::Plain);
        type_keys(&mut app, &format!("w{key}"));
        // What it asks about the disk is tested with that.
        app.asks.clear();
        app
    }

    fn written(app: &App) -> String {
        form(app).field.text().to_owned()
    }

    fn rows(app: &App) -> Vec<String> {
        let form = form(app);
        let rows = form.rows();
        rows.into_iter()
            .map(|row| form.texts(row).1.to_owned())
            .collect()
    }

    /// What the thread was asked to do.
    fn work(app: &mut App) -> Work {
        let asks = std::mem::take(&mut app.asks);
        match <[Ask; 1]>::try_from(asks).map(|[ask]| answers::asked(ask)) {
            Ok((_, Asked::Project(work))) => work,
            Ok(_) => panic!("something else was asked"),
            Err(asks) => panic!("{} asks, not one", asks.len()),
        }
    }

    /// The projects of the app as the registry would list them after `project` went
    /// away, or after the others were renamed to `labels`.
    fn listed(app: &App, without: &str) -> Vec<(Project, String)> {
        let all = app.spaces.iter();
        let all = all.filter(|space| space.project.as_str() != without);
        all.map(|space| {
            let display_name = space.label.parse::<DisplayName>().unwrap();
            let project = Project {
                display_name,
                ..project(space.project.as_str())
            };
            (project, space.label.clone())
        })
        .collect()
    }

    fn answer(app: &mut App, change: Change, result: Result<Changed, String>) {
        let form = app.project_form.as_ref().map_or(0, |form| form.number);
        app.answered(answers::project_changed(form, change, result));
    }

    fn removed(app: &mut App, which: &str) {
        let projects = listed(app, which);
        let done = Changed {
            projects,
            ..Changed::default()
        };
        answer(app, Change::Remove(name(which)), Ok(done));
    }

    fn said(app: &App) -> String {
        match &app.bottom {
            Bottom::Message(said) | Bottom::Done { text: said, .. } | Bottom::Wrong(said) => {
                said.clone()
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn typing_narrows_the_repositories_by_their_name_and_their_path() {
        let mut app = adding();
        assert_eq!(rows(&app).len(), 6);

        type_keys(&mut app, "api");
        assert_eq!(rows(&app), ["~/shop/api", "~/blog/api"]);

        type_keys(&mut app, "x");
        assert_eq!(rows(&app), Vec::<String>::new());
        erase(&mut app, 4);
        assert_eq!(rows(&app).len(), 6);

        type_keys(&mut app, "BLOG");
        assert_eq!(rows(&app), ["~/blog/api"], "case does not matter");
        erase(&mut app, 4);
        type_keys(&mut app, "work/pr");
        assert_eq!(
            rows(&app),
            ["~/work/price-importer"],
            "the path is searched"
        );
    }

    #[test]
    fn the_choice_moves_with_the_arrows_and_stops_at_the_ends() {
        let mut app = adding();
        press(&mut app, KeyCode::Up);
        assert_eq!(form(&app).at(6), 0);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(form(&app).at(6), 2);
        for _ in 0..10 {
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(form(&app).at(6), 5);
        press(&mut app, KeyCode::Enter);

        let Work::Add(path, _) = work(&mut app) else {
            panic!("a repository was not added");
        };
        assert_eq!(path, Path::new(HOME).join("work/price-importer"));
    }

    #[test]
    fn a_path_that_is_written_is_offered_as_the_last_row_and_is_what_enter_sends() {
        let mut app = adding();

        type_keys(&mut app, "/code/shop");

        assert_eq!(rows(&app), ["/code/shop"]);
        assert_eq!(form(&app).rows(), [Row::Typed]);
        press(&mut app, KeyCode::Enter);
        assert_eq!(work(&mut app), wanted(PathBuf::from("/code/shop")));
        assert!(
            form(&app).sending,
            "the dialog stays until the answer comes"
        );
    }

    #[test]
    fn a_written_path_comes_after_the_repositories_that_match_it() {
        let mut app = adding();

        type_keys(&mut app, "~/src/b");

        assert_eq!(rows(&app), ["~/src/billing", "~/src/b"]);
        assert_eq!(form(&app).at(2), 1, "what was written is taken");
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        assert_eq!(work(&mut app), wanted(Path::new(HOME).join("src/billing")));
    }

    #[test]
    fn a_tilde_becomes_the_home_directory_and_a_relative_path_is_refused() {
        let home = Some(Path::new(HOME));
        assert_eq!(path_of("~", home), Ok(PathBuf::from(HOME)));
        assert_eq!(path_of("~/a/b", home), Ok(Path::new(HOME).join("a/b")));
        assert_eq!(path_of("  /a/b  ", home), Ok(PathBuf::from("/a/b")));
        assert_eq!(path_of("a/b", home), Err(PATH_HINT.to_owned()));
        assert_eq!(path_of("~other/b", home), Err(PATH_HINT.to_owned()));
        assert_eq!(path_of("", home), Err(PATH_HINT.to_owned()));
        assert!(path_of("~/a", None).is_err());
        assert_eq!(path_of("/a", None), Ok(PathBuf::from("/a")));

        let mut app = adding();
        type_keys(&mut app, "~/code/shop");
        press(&mut app, KeyCode::Enter);
        assert_eq!(work(&mut app), wanted(Path::new(HOME).join("code/shop")));
    }

    #[test]
    fn a_relative_path_is_not_offered_and_enter_says_how_a_path_begins() {
        let mut app = adding();
        type_keys(&mut app, "zzz");
        assert_eq!(rows(&app), Vec::<String>::new());

        press(&mut app, KeyCode::Enter);

        assert!(app.asks.is_empty());
        let error = form(&app).error.clone().unwrap();
        assert!(error.ends_with(PATH_HINT), "{error}");
        assert!(!form(&app).sending);
        let screen = text(&render(&mut app, 120, 34));
        assert!(screen.contains(&error), "{screen}");
        assert!(
            screen.contains(&format!("Nothing found. {PATH_HINT}")),
            "{screen}"
        );
        // Writing again takes the error away.
        type_keys(&mut app, "/");
        assert_eq!(form(&app).error, None);
    }

    #[test]
    fn the_name_of_a_written_path_is_the_name_of_its_folder() {
        assert_eq!(name_of("/code/shop"), "shop");
        assert_eq!(name_of("~/code/shop/"), "shop");
        assert_eq!(name_of("~"), "~");
    }

    #[test]
    fn the_repositories_that_could_not_be_found_say_why_and_a_path_can_still_be_written() {
        let mut app = managing(Scheme::Plain);
        type_keys(&mut app, "wn");
        let Some((number, Asked::Repositories)) = app.asks.pop().map(answers::asked) else {
            panic!("the repositories were not asked for");
        };
        app.answered(answers::repositories(
            number,
            Err("the home directory is not known".to_owned()),
        ));
        let screen = text(&render(&mut app, 120, 34));
        assert!(
            screen.contains("The home directory is not known"),
            "{screen}"
        );

        type_keys(&mut app, "/code/shop");
        press(&mut app, KeyCode::Enter);

        assert_eq!(work(&mut app), wanted(PathBuf::from("/code/shop")));
    }

    #[test]
    fn the_rename_dialog_has_the_name_and_not_the_label_and_a_path_below() {
        let mut app = projects_app(
            Scheme::Plain,
            &[
                ("app", "shop (/code/app)", Vec::new()),
                ("api", "api", Vec::new()),
            ],
        );
        type_keys(&mut app, "we");

        assert_eq!(written(&app), "app");
        assert_eq!(form(&app).label, "shop (/code/app)");
        let screen = text(&render(&mut app, 120, 34));
        assert!(screen.contains("Project shop (/code/app)"), "{screen}");
        assert!(screen.contains("/code/app"), "{screen}");
    }

    #[test]
    fn a_name_that_is_refused_shows_why_and_the_same_name_just_closes() {
        let mut app = about('e');
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        type_keys(&mut app, "  ");

        press(&mut app, KeyCode::Enter);

        assert!(app.asks.is_empty());
        let error = form(&app).error.clone().unwrap();
        assert!(error.contains("blank"), "{error}");
        let screen = text(&render(&mut app, 120, 34));
        assert!(screen.contains("it is blank"), "{screen}");

        let mut app = about('e');
        press(&mut app, KeyCode::Enter);
        assert!(app.project_form.is_none() && app.asks.is_empty());
        assert!(app.list_has_keys(), "the list keeps the keys");
    }

    #[test]
    fn a_new_name_is_sent_with_the_project_it_is_for() {
        let mut app = about('e');
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        type_keys(&mut app, "shop");

        press(&mut app, KeyCode::Enter);

        let display_name: DisplayName = "shop".parse().unwrap();
        let renames = Work::Arrange(name("app"), Some(display_name), None);
        assert_eq!(work(&mut app), renames);
    }

    #[test]
    fn nothing_can_be_asked_twice_while_the_answer_has_not_come() {
        let mut app = about('D');
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        type_keys(&mut app, "x");
        assert_eq!(work(&mut app), Work::Remove(name("app")));

        let mut app = about('e');
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('y'));
        press(&mut app, KeyCode::Enter);
        assert_eq!(written(&app), "appx", "nothing is written while it is sent");
        assert_eq!(app.asks.len(), 1);

        let mut app = adding();
        type_keys(&mut app, "/a");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        app.paste_into_project_form("bc");
        assert_eq!(app.asks.len(), 1);
        assert_eq!(written(&app), "/a");
    }

    #[test]
    fn while_one_of_these_dialogs_is_open_no_key_reaches_the_list_or_the_board() {
        for open in ["wn", "we", "wD"] {
            let mut app = managing(Scheme::Plain);
            render(&mut app, 132, 40);
            type_keys(&mut app, open);
            app.asks.clear();
            let before = shown(&app).to_owned();
            let selected = app.spaces.shown().selected;

            for key in "jk123wbqnDeh\t ".chars() {
                press(&mut app, KeyCode::Char(key));
            }
            for code in [
                KeyCode::Left,
                KeyCode::Right,
                KeyCode::Tab,
                KeyCode::PageDown,
            ] {
                press(&mut app, code);
            }
            assert!(app.project_form.is_some(), "{open}");
            assert_eq!(shown(&app), before, "{open}");
            assert_eq!(app.spaces.shown().selected, selected, "{open}");
            assert!(!app.leave, "{open}");
            assert!(!matches!(app.bottom, Bottom::Leave(_)), "{open}");
            assert!(app.list_has_keys(), "{open}");
            assert!(app.form.is_none() && app.details.is_none(), "{open}");
            assert!(app.to_session.is_empty(), "{open}");
        }
    }

    #[test]
    fn escape_cancels_each_dialog_and_the_list_keeps_the_keys() {
        for open in ["wn", "we", "wD"] {
            let mut app = managing(Scheme::Plain);
            type_keys(&mut app, open);
            app.asks.clear();

            press(&mut app, KeyCode::Esc);

            assert!(app.project_form.is_none(), "{open}");
            assert!(app.asks.is_empty(), "{open}");
            assert!(app.list_has_keys(), "{open}");
            assert_eq!(app.bottom, Bottom::Keys, "{open}");
        }
    }

    #[test]
    fn the_cross_cancels_and_a_click_beside_a_dialog_with_text_says_what_would_be_lost() {
        let mut app = adding();
        render(&mut app, 120, 34);
        let (_, cross) = app.hits.window();
        let outside = (0, 33);
        type_keys(&mut app, "/code");

        click(&mut app, outside);

        assert!(app.project_form.is_some());
        let screen = text(&render(&mut app, 120, 34));
        assert!(screen.contains("Still open"), "{screen}");
        click(&mut app, (cross.x, cross.y));
        assert!(app.project_form.is_none());

        let mut app = adding();
        render(&mut app, 120, 34);
        click(&mut app, outside);
        assert!(
            app.project_form.is_none(),
            "without text a click beside it closes it"
        );
    }

    #[test]
    fn a_click_on_a_repository_adds_it_and_the_wheel_moves_the_choice() {
        let mut app = adding();
        render(&mut app, 120, 34);
        let area = app.hits.place(&Does::Pick(2)).unwrap();

        click(&mut app, (area.x + 2, area.y));

        let Work::Add(path, _) = work(&mut app) else {
            panic!("a repository was not added");
        };
        assert_eq!(path, Path::new(HOME).join("src/billing"));

        let mut app = adding();
        render(&mut app, 120, 34);
        for kind in [
            MouseEventKind::ScrollDown,
            MouseEventKind::ScrollDown,
            MouseEventKind::ScrollUp,
        ] {
            mouse(&mut app, kind, (30, 12));
        }
        assert_eq!(form(&app).at(6), 1);
    }

    #[test]
    fn a_refusal_stays_in_the_dialog_and_it_can_be_tried_again() {
        let mut app = about('D');
        press(&mut app, KeyCode::Enter);
        assert!(form(&app).sending);

        answer(
            &mut app,
            Change::Remove(name("app")),
            Err("task 3 is running".to_owned()),
        );

        assert!(!form(&app).sending);
        assert_eq!(form(&app).error.as_deref(), Some("Task 3 is running"));
        assert!(text(&render(&mut app, 120, 34)).contains("Task 3 is running"));
        assert_eq!(app.spaces.iter().count(), 4, "the project stays");
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        assert_eq!(work(&mut app), Work::Remove(name("app")));
    }

    #[test]
    fn a_project_that_is_removed_leaves_the_list_with_the_keys_on_the_one_that_takes_its_place() {
        let mut app = about('D');
        let api = app.spaces.by_project(&name("api"));
        let api_chose = api.and_then(|space| space.selected);
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        removed(&mut app, "app");

        assert!(app.project_form.is_none());
        assert_eq!(shown(&app), "api");
        assert!(app.list_has_keys());
        assert_eq!(
            app.bottom,
            Bottom::done("Removed app from nook. Its repository is as it was.")
        );
        assert!(app.spaces.by_project(&name("app")).is_none());
        assert_eq!(app.spaces.shown().selected, api_chose);
        // `esc` goes where `enter` goes: there is no project from before any more.
        press(&mut app, KeyCode::Esc);
        assert!(!app.list_has_keys());
        assert_eq!(shown(&app), "api");
    }

    #[test]
    fn a_project_in_the_middle_that_is_removed_keeps_the_choice_of_the_others() {
        let mut app = managing(Scheme::Plain);
        let chosen = app
            .spaces
            .by_project(&name("docs"))
            .map(|space| space.selected);
        type_keys(&mut app, "wjjD");
        assert_eq!(form(&app).label, "website");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        removed(&mut app, "website");

        assert_eq!(shown(&app), "docs");
        assert!(app.list_has_keys());
        let labels: Vec<_> = app
            .spaces
            .iter()
            .map(|space| space.label.as_str())
            .collect();
        assert_eq!(labels, ["app", "api", "docs"]);
        assert_eq!(
            app.spaces
                .by_project(&name("docs"))
                .map(|space| space.selected),
            chosen
        );
        // The project from before is where `esc` goes.
        press(&mut app, KeyCode::Esc);
        assert!(!app.list_has_keys());
        assert_eq!(shown(&app), "app");
    }

    #[test]
    fn the_project_from_before_that_is_removed_makes_escape_act_like_enter() {
        let mut app = managing(Scheme::Plain);
        type_keys(&mut app, "wj");
        assert_eq!(app.choosing, Some(Entry::Project(name("app"))));
        // The dialog is open and the project from before is removed meanwhile.
        type_keys(&mut app, "D");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        let done = Changed {
            projects: listed(&app, "app"),
            ..Changed::default()
        };
        answer(&mut app, Change::Remove(name("app")), Ok(done));

        assert_eq!(shown(&app), "api");
        assert_eq!(app.choosing, Some(Entry::Project(name("api"))));
        press(&mut app, KeyCode::Esc);
        assert!(!app.list_has_keys());
        assert!(!matches!(app.bottom, Bottom::Leave(_)));
    }

    #[test]
    fn the_last_project_that_is_removed_leaves_the_screen_without_a_project() {
        let mut app = projects_app(Scheme::Plain, &[("app", "app", Vec::new())]);
        type_keys(&mut app, "wD");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        removed(&mut app, "app");

        assert!(app.spaces.is_empty() && app.list_has_keys());
        let screen = text(&render(&mut app, 120, 34));
        assert!(screen.contains("No projects yet. n adds one."), "{screen}");
        assert!(
            screen.contains("Removed app from nook. Its repository is as it was."),
            "{screen}"
        );
        press(&mut app, KeyCode::Char('D'));
        press(&mut app, KeyCode::Char('e'));
        assert!(app.project_form.is_none(), "there is nothing to change");
        press(&mut app, KeyCode::Char('n'));
        assert!(app.project_form.is_some());
    }

    #[test]
    fn what_was_open_for_a_project_that_is_removed_is_gone() {
        let mut app = managing(Scheme::Plain);
        render(&mut app, 132, 40);
        type_keys(&mut app, "wD");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        app.bottom = Bottom::Keys;

        removed(&mut app, "app");

        assert!(app.details.is_none() && app.talk.is_none() && app.closed.is_none());
        assert!(app.form.is_none());
        assert_eq!(app.search, None);
    }

    #[test]
    fn an_answer_for_a_dialog_that_was_closed_meanwhile_is_told_at_the_bottom() {
        let mut app = about('D');
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        let number = form(&app).number;
        press(&mut app, KeyCode::Esc);
        assert!(app.project_form.is_none());

        let done = Changed {
            projects: listed(&app, "app"),
            ..Changed::default()
        };
        app.answered(answers::project_changed(
            number,
            Change::Remove(name("app")),
            Ok(done),
        ));

        assert_eq!(app.spaces.iter().count(), 3);
        assert_eq!(
            said(&app),
            "Removed app from nook. Its repository is as it was."
        );

        let mut app = about('D');
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        let number = form(&app).number;
        press(&mut app, KeyCode::Esc);
        app.answered(answers::project_changed(
            number,
            Change::Remove(name("app")),
            Err("task 3 is running".to_owned()),
        ));
        assert_eq!(said(&app), "app was not removed: task 3 is running");
        assert_eq!(app.spaces.iter().count(), 4);
    }

    #[test]
    fn an_answer_for_another_dialog_does_not_close_the_one_that_is_open() {
        let mut app = about('e');
        let other = form(&app).number + 10;

        app.answered(answers::project_changed(
            other,
            Change::Remove(name("api")),
            Err("task 3 is running".to_owned()),
        ));

        assert!(app.project_form.is_some());
        assert_eq!(form(&app).error, None);
        app.answered(answers::repositories(other, Ok(repositories())));
        assert!(form(&app).found.is_none());
    }

    #[test]
    fn a_name_that_is_changed_shows_in_the_list_and_the_labels_of_the_others_follow() {
        let mut app = about('e');
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        type_keys(&mut app, "api");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        let renamed = Project {
            display_name: "api".parse().unwrap(),
            ..project("app")
        };
        let projects = vec![
            (renamed, "api (/code/app)".to_owned()),
            (project("api"), "api (/code/api)".to_owned()),
            (project("website"), "website".to_owned()),
            (project("docs"), "docs".to_owned()),
        ];
        let done = Changed {
            projects,
            is_renamed: true,
            ..Changed::default()
        };

        answer(&mut app, Change::Rename(name("app")), Ok(done));

        assert!(app.project_form.is_none());
        assert!(app.list_has_keys(), "the list keeps the keys");
        assert_eq!(shown(&app), "app");
        assert_eq!(said(&app), "The project is now called api.");
        let screen = text(&render(&mut app, 132, 40));
        assert!(screen.contains("api (/code/app)"), "{screen}");
        assert!(screen.contains("api (/code/api)"), "{screen}");
    }

    fn added(how: How, nook_toml: Result<NookToml, String>) -> Added {
        Added {
            project: name("shop"),
            how,
            nook_toml,
            kind_hints: Vec::new(),
        }
    }

    fn adds(app: &mut App, added: Added) {
        let mut projects = listed(app, "");
        projects.push((project("shop"), "shop".to_owned()));
        let done = Changed {
            projects,
            added: Some(added),
            ..Changed::default()
        };
        answer(app, Change::Add, Ok(done));
    }

    #[test]
    fn a_project_that_is_added_shows_its_board_with_the_keys_and_says_to_review_nook_toml() {
        let mut app = adding();
        type_keys(&mut app, "/code/shop");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        let created = NookToml::Created(PathBuf::from("/code/shop/nook.toml"));
        adds(&mut app, added(How::New, Ok(created)));

        assert!(app.project_form.is_none());
        assert_eq!(shown(&app), "shop");
        assert!(!app.list_has_keys(), "the board has the keys");
        assert_eq!(
            said(&app),
            "Added shop. Review nook.toml and commit it to the default branch. \
             Nook reads it only from there."
        );
        assert_eq!(app.to_follow.len(), 1, "its board is followed");
        assert_eq!(app.to_follow[0].project, name("shop"));
    }

    #[test]
    fn a_project_that_is_added_says_nothing_more_when_nook_toml_was_there() {
        let mut app = adding();
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        let kept = NookToml::Kept(PathBuf::from("/code/shop/nook.toml"));
        adds(&mut app, added(How::New, Ok(kept)));

        assert_eq!(said(&app), "Added shop.");
    }

    #[test]
    fn a_project_that_is_added_says_which_agent_has_no_kind() {
        let mut app = adding();
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        let kept = NookToml::Kept(PathBuf::from("/code/shop/nook.toml"));
        let added = Added {
            kind_hints: vec!["add the kind of main".to_owned()],
            ..added(How::New, Ok(kept))
        };
        adds(&mut app, added);

        assert_eq!(said(&app), "Added shop. Note: add the kind of main.");
    }

    #[test]
    fn a_project_that_is_added_again_says_its_tasks_are_back() {
        let mut app = adding();
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        adds(&mut app, added(How::Again, Ok(NookToml::NotNeeded)));

        assert_eq!(said(&app), "Added shop again. Its tasks are back.");
    }

    #[test]
    fn a_project_that_was_in_the_list_is_shown_and_not_added_twice() {
        let mut app = adding();
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        let done = Changed {
            projects: listed(&app, ""),
            added: Some(Added {
                project: name("docs"),
                how: How::Already,
                nook_toml: Ok(NookToml::NotNeeded),
                kind_hints: Vec::new(),
            }),
            ..Changed::default()
        };

        answer(&mut app, Change::Add, Ok(done));

        assert_eq!(shown(&app), "docs");
        assert!(!app.list_has_keys());
        assert_eq!(said(&app), "docs is already in the list.");
        assert!(app.to_follow.is_empty());
        assert_eq!(app.spaces.iter().count(), 4);
    }

    #[test]
    fn a_project_whose_nook_toml_could_not_be_written_is_added_and_the_message_says_what_failed() {
        let mut app = adding();
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        adds(
            &mut app,
            added(How::New, Err("permission denied".to_owned())),
        );

        assert_eq!(shown(&app), "shop");
        assert_eq!(
            app.bottom,
            Bottom::Wrong("Added shop. Writing nook.toml failed: permission denied".to_owned())
        );
    }

    #[test]
    fn a_project_that_is_added_after_its_dialog_was_closed_is_told_and_the_keys_stay() {
        let mut app = adding();
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        let number = form(&app).number;
        press(&mut app, KeyCode::Esc);
        let mut projects = listed(&app, "");
        projects.push((project("shop"), "shop".to_owned()));
        let done = Changed {
            projects,
            added: Some(added(How::New, Ok(NookToml::NotNeeded))),
            ..Changed::default()
        };

        app.answered(answers::project_changed(number, Change::Add, Ok(done)));

        assert_eq!(shown(&app), "app");
        assert!(app.list_has_keys());
        assert_eq!(said(&app), "Added shop.");
        assert_eq!(app.spaces.iter().count(), 5);
        assert_eq!(app.to_follow.len(), 1);
    }

    #[test]
    fn a_project_that_is_added_without_one_before_is_shown() {
        let mut app = crate::fixtures::no_project(Scheme::Plain);
        type_keys(&mut app, "n");
        app.asks.clear();
        type_keys(&mut app, "/code/shop");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();

        adds(&mut app, added(How::New, Ok(NookToml::NotNeeded)));

        assert_eq!(shown(&app), "shop");
        assert!(!app.list_has_keys());
    }

    #[test]
    fn what_the_thread_of_a_removed_project_says_late_changes_nothing_even_if_the_project_comes_back()
     {
        let mut app = managing(Scheme::Plain);
        let old = app.spaces.by_project(&name("docs")).unwrap().number;
        type_keys(&mut app, "wjjjD");
        assert_eq!(form(&app).label, "docs");
        press(&mut app, KeyCode::Enter);
        app.asks.clear();
        removed(&mut app, "docs");
        assert!(app.spaces.by_number_mut(old).is_none());

        // The project is added again: it is a new space with a number of its own.
        let mut projects = listed(&app, "");
        projects.push((project("docs"), "docs".to_owned()));
        let done = Changed {
            projects,
            added: Some(Added {
                project: name("docs"),
                how: How::Again,
                nook_toml: Ok(NookToml::NotNeeded),
                kind_hints: Vec::new(),
            }),
            ..Changed::default()
        };
        type_keys(&mut app, "wn");
        app.asks.clear();
        answer(&mut app, Change::Add, Ok(done));
        let new = app.spaces.by_project(&name("docs")).unwrap().number;
        assert_ne!(new, old);

        let late = Response::Snapshot(Snapshot {
            seq: 1,
            tasks: vec![task(9, TaskState::Running, "late", 1)],
        });
        app.daemon(old, Update::Message(late.clone()));
        assert_eq!(
            app.spaces
                .by_project(&name("docs"))
                .unwrap()
                .live
                .tasks()
                .count(),
            0
        );
        app.daemon(old, Update::Lost("late".to_owned()));
        app.daemon(new, Update::Message(late));
        assert_eq!(
            app.spaces
                .by_project(&name("docs"))
                .unwrap()
                .live
                .tasks()
                .count(),
            1
        );
    }

    #[test]
    fn the_keys_that_add_the_repository_are_seen_in_80_columns_after_a_long_name() {
        let mut app = managing(Scheme::Plain);
        app.started_in_unregistered(Path::new(HOME).join("a-long-name-".repeat(20)));

        let screen = text(&render(&mut app, 80, 24));

        assert!(
            screen.contains("is not in nook. w and then n adds it."),
            "{screen}"
        );
    }

    #[test]
    fn the_paste_goes_into_the_field_and_narrows_the_rows() {
        let mut app = adding();

        app.paste_into_project_form("billing");

        assert_eq!(rows(&app), ["~/src/billing"]);
        let mut app = about('D');
        app.paste_into_project_form("x");
        assert!(app.project_form.is_some());
    }
}
