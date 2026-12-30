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
use nook_core::project::lead_may::LeadMay;
use nook_core::project::{DisplayName, Project, ProjectName};
pub(crate) use nook_core::protocol::{AddedProject as Added, HowAdded as How};
use nook_core::protocol::{GroupId, GroupName, LeadKey, ProjectGroup};
use nook_core::stop::Stop;
use nook_core::ui_settings::KeyAction;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, Bottom};
use crate::asker::{Ask, File, Then, Want, Work};
use crate::field::Field;
use crate::form::sentence;
use crate::group_form::GroupRow;
use crate::keys::{fill, in_the_list};
use crate::machine::Machine;
use crate::may_form::{Focus, MayRows, does_now, with_may};
use crate::project_group::Entry;
use crate::retry_stop;
use crate::space::{Space, Spaces};
use crate::text::{fit, fold};

pub(crate) mod disk;

/// What a path begins with, which is said where nothing fits.
pub(crate) const PATH_HINT: &str = "A path begins with / or ~.";

/// How many columns of a message are for the name of a folder, so that what follows
/// it is seen in 80 columns.
const SAID_NAME: usize = 35;

/// What a dialog about a project or a group is for, and which one it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Add,
    /// Its name, its group, or both.
    Rename(ProjectName),
    Remove(ProjectName),
    Stop(ProjectName),
    Start(ProjectName),
    /// Its automatic retries, which Nook stopped.
    AllowRetries(ProjectName),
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
    /// Whether the project or the group has another name now.
    pub(crate) is_renamed: bool,
    /// Whether the project is in another group now, or in none anymore.
    pub(crate) is_regrouped: bool,
    /// The group that lost its last project and is gone.
    pub(crate) removed_group: Option<GroupName>,
    /// What the lead may do now, if the user changed that.
    pub(crate) lead_may: Option<LeadMay>,
}

/// A Git repository that the dialog offers.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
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
#[cfg_attr(test, derive(Clone))]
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
    /// What the lead may do, in the dialogs that change a project or a group.
    pub(crate) may: Option<MayRows>,
    /// Who stopped it and why, if it was stopped when the dialog was opened. In the dialog that
    /// allows its automatic retries, that is about those.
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
        let changes = matches!(change, Change::Rename(_) | Change::RenameGroup(_));
        Self {
            may: changes.then(MayRows::default),
            number,
            change,
            label: String::new(),
            folder: String::new(),
            group: None,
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
        let stop = if matches!(change, Change::AllowRetries(_)) {
            space.live.retry_stop().map(retry_stop::sentence_of)
        } else {
            space.live.stop().map(stop_sentence)
        };
        Self {
            label: space.label.clone(),
            folder: shown_path(&space.folder, home),
            group,
            stop: stop.unwrap_or_default(),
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
        self.field.text() != self.first
            || group.is_some_and(|group| group.change().is_some())
            || self.may.as_ref().and_then(MayRows::change).is_some()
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
        if self.focus() != Focus::Name {
            return None;
        }
        match self.change {
            Change::Add | Change::Rename(_) | Change::Stop(_) | Change::RenameGroup(_) => {
                Some(&mut self.field)
            }
            Change::Remove(_)
            | Change::Start(_)
            | Change::AllowRetries(_)
            | Change::RemoveGroup(_) => None,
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

    /// What a dialog that changes a project or a group is to do, or `None` if all is as it was.
    fn work_to_change(&self) -> Result<Option<Work>, String> {
        let may = self.may.as_ref().and_then(MayRows::change);
        Ok(match &self.change {
            Change::Rename(project) => {
                let name = self.new_name::<DisplayName>()?;
                let group = self.group.as_ref().and_then(GroupRow::change);
                let is_other = name.is_some() || group.is_some();
                let work = is_other.then(|| Work::Arrange(project.clone(), name, group));
                with_may(LeadKey::Project(project.clone()), may, work)
            }
            Change::RenameGroup(id) => {
                let name = self.new_name()?;
                let work = name.map(|name| Work::RenameGroup(id.clone(), name));
                with_may(LeadKey::Group(id.clone()), may, work)
            }
            _ => None,
        })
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
            fill(&self.keys(), "<add_project> adds it.")
        } else {
            in_the_list(&self.keys(), KeyAction::AddProject, "adds it.")
        };
        self.bottom = Bottom::Message(format!("{name} is not in nook. {keys}"));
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
            | Change::Start(project)
            | Change::AllowRetries(project) => {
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
        let lead = match &form.change {
            Change::Rename(project) => Some(LeadKey::Project(project.clone())),
            Change::RenameGroup(id) => Some(LeadKey::Group(id.clone())),
            _ => None,
        };
        if let Some(lead) = lead {
            self.ask_what_the_lead_may(number, lead);
        }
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
            KeyCode::Tab => form.go(form.beside(true)),
            KeyCode::BackTab => form.go(form.beside(false)),
            KeyCode::Left if matches!(form.focus(), Focus::May(_)) => form.step_may(-1),
            KeyCode::Right if matches!(form.focus(), Focus::May(_)) => form.step_may(1),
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
            Change::Rename(_) | Change::RenameGroup(_) => match form.work_to_change() {
                Ok(None) => return true,
                Ok(Some(work)) => self.ensure_same_version().map(|()| work),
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
            Change::AllowRetries(project) => {
                let ready = self.ensure_same_version();
                ready.map(|()| Work::AllowRetries(project))
            }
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
        if let Some(form) = form {
            form.go(if has_keys { Focus::Group } else { Focus::Name });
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
                    if let Some(may) = &mut open.may {
                        may.was_refused();
                    }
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
            | Change::Start(project)
            | Change::AllowRetries(project) => self.label_of(project),
            Change::RemoveGroup(id) | Change::RenameGroup(id) => self.name_of_group(id),
            Change::Add => String::new(),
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
            (Change::RenameGroup(id), _) => {
                let renamed = match self.spaces.group(id) {
                    Some(group) => format!("The group is now called {}.", quoted(&group.name)),
                    None => "The group was renamed, and is gone meanwhile.".to_owned(),
                };
                Bottom::done(match done.lead_may {
                    Some(may) if done.is_renamed => {
                        format!("{renamed} {}", does_now("Its lead", may))
                    }
                    Some(may) => does_now(&format!("The lead of {}", quoted_text(&label)), may),
                    None => renamed,
                })
            }
            (Change::RemoveGroup(_), _) => Bottom::done(format!(
                "Removed the group “{}”. Its projects stay in nook.",
                fit(&label, SAID_NAME)
            )),
            (Change::Remove(_), _) => Bottom::done(format!(
                "Removed {label} from nook. Its repository is as it was.{gone}"
            )),
            (Change::Stop(_), _) => Bottom::done(format!("Stopped {label}.")),
            (Change::Start(_), _) => Bottom::done(format!("Started {label}.")),
            (Change::AllowRetries(_), _) => {
                Bottom::done(format!("Allowed the automatic retries of {label}."))
            }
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
            Change::AllowRetries(project) => {
                let label = self.label_of(project);
                format!("The automatic retries of {label} were not allowed")
            }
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
    quoted_text(group.as_str())
}

fn quoted_text(name: &str) -> String {
    format!("“{}”", fit(name, SAID_NAME))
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
    if let Some(may) = done.lead_may {
        said.push(if said.is_empty() {
            does_now(&format!("The lead of {label}"), may)
        } else {
            does_now("Its lead", may)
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
mod tests;
