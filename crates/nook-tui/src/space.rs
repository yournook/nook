//! What the UI knows of each registered project, and which one is shown.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nook_protocol::board::{Board, Group};
use nook_protocol::project::{DisplayName, Project, ProjectName};
use nook_protocol::protocol::Response;
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::{Task, TaskId};

use crate::app::Link;
use crate::details::Looked;
use crate::machine::{MachineGroup, MachineId, ProjectKey};
use crate::project_group::GroupSpace;
use crate::talk::Decided;

/// Tells the thread that follows a project that its space is gone. The flag is
/// set when this is dropped, so that no way of removing a space can forget it.
#[derive(Debug, Default)]
struct Gone(Arc<AtomicBool>);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// The copy of a space in a test is a space of its own: the end of one is not that of the
/// other.
#[cfg(test)]
impl Clone for Gone {
    fn clone(&self) -> Self {
        Self(Arc::new(AtomicBool::new(self.0.load(Ordering::Acquire))))
    }
}

/// What a thread needs to follow the project of a space.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ToFollow {
    /// The number of the space, which marks everything that the thread tells.
    pub(crate) number: u64,
    pub(crate) project: ProjectKey,
    /// Whether the space is gone. A thread for which that is true ends and does
    /// not come back, also if the same project is added again: that is a new space.
    pub(crate) gone: Arc<AtomicBool>,
}

/// The task that is chosen on the board of a project, and where it was in its group.
#[derive(Debug, Clone, Copy)]
struct Choice {
    selected: Option<TaskId>,
    anchor: Option<(Group, usize)>,
}

/// What the UI knows of one project: its tasks, how it stands with the daemon,
/// and what is chosen on its board.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Space {
    /// The number of its subscription. It is unique in the life of the UI, so that
    /// a project that was removed and added again never gets what the thread of
    /// its first subscription tells.
    pub(crate) number: u64,
    pub(crate) project: ProjectKey,
    /// The name of the project, as shown to a person. It is the display name, and
    /// the folder after it if another project has the same one.
    pub(crate) label: String,
    /// The display name of the project, which a person can change.
    pub(crate) display_name: String,
    /// The folder of the repository: the parent of the Git directory if that is
    /// named `.git`, else the Git directory.
    pub(crate) folder: PathBuf,
    pub(crate) link: Link,
    pub(crate) live: LiveTasks,
    /// Whether a snapshot has come, so that what comes later can be compared with
    /// what was known.
    known: bool,
    /// Whether a task began to need the user since the board was last open. The
    /// list of projects shows it with `●`.
    pub(crate) is_marked: bool,
    pub(crate) selected: Option<TaskId>,
    /// Where the selected task was in its group, to choose the task that takes
    /// its place if it leaves the board.
    anchor: Option<(Group, usize)>,
    /// What was chosen on its own board, from when the board of its group is shown until that
    /// of one project is. Meanwhile, `selected` follows the board of the group.
    own: Option<Choice>,
    /// The first card that is shown of each column.
    pub(crate) scroll: [usize; 4],
    /// The first row that is shown of the list.
    pub(crate) list_scroll: usize,
    pub(crate) looked: Looked,
    pub(crate) decided: Decided,
    /// The tasks about which the daemon was asked to start a conversation, until it
    /// answers.
    pub(crate) starting: BTreeSet<TaskId>,
    /// The task to choose once it is on the board, which the user has just created or
    /// taken back, and whether its conversation is to be opened.
    pub(crate) follow: Option<(TaskId, bool)>,
    gone: Gone,
}

/// The folder of the repository that `project` has now.
fn folder_of(project: &Project) -> PathBuf {
    let git_dir = &project.git_dir;
    match git_dir.parent() {
        Some(parent) if git_dir.file_name() == Some(OsStr::new(".git")) => parent.to_owned(),
        _ => git_dir.clone(),
    }
}

impl Space {
    fn new(number: u64, machine: MachineId, project: &Project, label: String) -> Self {
        let name = project.name.clone();
        Self {
            number,
            project: ProjectKey { machine, name },
            label,
            display_name: project.display_name.to_string(),
            folder: folder_of(project),
            link: Link::Connecting,
            live: LiveTasks::default(),
            known: false,
            is_marked: false,
            selected: None,
            anchor: None,
            own: None,
            scroll: [0; 4],
            list_scroll: 0,
            looked: Looked::new(),
            decided: Decided::new(),
            starting: BTreeSet::new(),
            follow: None,
            gone: Gone::default(),
        }
    }

    /// What a thread needs to follow this project.
    pub(crate) fn to_follow(&self) -> ToFollow {
        ToFollow {
            number: self.number,
            project: self.project.clone(),
            gone: Arc::clone(&self.gone.0),
        }
    }

    /// Takes in the names and the folder of `project`, which may have changed.
    fn take_names(&mut self, project: &Project, label: &str) {
        label.clone_into(&mut self.label);
        self.display_name = project.display_name.to_string();
        self.folder = folder_of(project);
    }

    pub(crate) fn board(&self) -> Board {
        Board::new(&self.live)
    }

    /// How many tasks are in each group.
    pub(crate) fn counts(&self) -> Counts {
        Counts::of(&self.live)
    }

    /// Takes in a message of the subscription. Returns the tasks that now need the
    /// user and did not before. The tasks that wait in the first snapshot are not
    /// new, so they do not count. This is the one place that compares what comes with
    /// what was known, for every kind of message.
    pub(crate) fn apply(&mut self, message: Response) -> BTreeSet<TaskId> {
        let before = self.waiting();
        let is_snapshot = matches!(message, Response::Snapshot { .. });
        self.live.apply(message);
        let entered = if self.known {
            &self.waiting() - &before
        } else {
            BTreeSet::new()
        };
        self.known |= is_snapshot;
        entered
    }

    /// The tasks that need the user.
    fn waiting(&self) -> BTreeSet<TaskId> {
        let tasks = self.live.tasks();
        let waiting = tasks.filter(|it| it.needs_person());
        waiting.map(|overview| overview.id).collect()
    }

    /// Makes the selection fit the tasks: the task that is followed is chosen once
    /// it is on the board, the selected task is followed wherever it goes, and if
    /// it leaves the board, the task at its place is chosen. Returns the task
    /// whose conversation is to be opened, if the user asked for one.
    pub(crate) fn sync(&mut self) -> Option<TaskId> {
        let followed = self.choose_followed();
        self.keep_a_selection();
        followed.and_then(|(id, talks)| talks.then_some(id))
    }

    /// Chooses the task that is followed once it is on the board, also on its own board if what
    /// was chosen there was put aside. Returns it, and whether its conversation is to be opened.
    pub(crate) fn choose_followed(&mut self) -> Option<(TaskId, bool)> {
        let is_open = |(id, _): &(TaskId, bool)| {
            let overview = self.live.task(*id);
            overview.is_some_and(|overview| !overview.state.is_closed())
        };
        let (id, talks) = self.follow.filter(is_open)?;
        self.follow = None;
        self.select(id);
        if self.own.take().is_some() {
            self.put_choice_aside();
        }
        Some((id, talks))
    }

    fn keep_a_selection(&mut self) {
        let board = self.board();
        if let Some(position) = self.selected.and_then(|id| board.position(id)) {
            self.anchor = Some(position);
            return;
        }
        let chosen = match self.anchor {
            Some(anchor) => board
                .near(anchor)
                .map(|(group, index)| board.column(group)[index]),
            None => board.first(),
        };
        self.selected = chosen;
        self.anchor = chosen.and_then(|id| board.position(id));
    }

    pub(crate) fn select(&mut self, id: TaskId) {
        self.selected = Some(id);
        self.anchor = self.board().position(id);
    }

    /// Remembers what is chosen on its own board, while the board of its group chooses.
    pub(crate) fn put_choice_aside(&mut self) {
        self.own.get_or_insert(Choice {
            selected: self.selected,
            anchor: self.anchor,
        });
    }

    /// The card that the board of the group chose stays chosen on its own board too.
    pub(crate) fn keep_choice(&mut self) {
        self.own = None;
    }

    /// The selected task.
    pub(crate) fn selected_task(&self) -> Option<&Task> {
        self.selected.and_then(|id| self.live.task(id))
    }
}

/// How many tasks of a project are in each group of the board.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts([usize; 4]);

impl Counts {
    fn of(live: &LiveTasks) -> Self {
        let mut counts = [0; 4];
        for overview in live.tasks() {
            if let Some(group) = overview.group() {
                counts[group.column()] += 1;
            }
        }
        Self(counts)
    }

    pub(crate) fn of_group(self, group: Group) -> usize {
        self.0[group.column()]
    }

    /// These and the `other` ones together.
    pub(crate) fn plus(self, other: Self) -> Self {
        Self(std::array::from_fn(|at| self.0[at] + other.0[at]))
    }

    /// Whether no task is open.
    pub(crate) fn is_zero(self) -> bool {
        self.0.iter().all(|&count| count == 0)
    }
}

/// What [`Spaces::fit`] changed besides the names.
#[derive(Debug, Default)]
pub(crate) struct Fitted {
    /// The spaces that are new, which have no thread that follows them yet.
    pub(crate) added: Vec<ToFollow>,
    /// Whether the shown project is gone, so that another one is shown now.
    pub(crate) shown_is_gone: bool,
}

/// The projects in their order, those of each machine together, and which one is shown.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Spaces {
    all: Vec<Space>,
    /// The place of the shown one in `all`. While the board of a group is shown, it is the
    /// project of the chosen card.
    pub(crate) shown: usize,
    pub(crate) groups: Vec<GroupSpace>,
    /// The group whose board is shown, if it is not that of one project.
    pub(crate) shown_group: Option<MachineGroup>,
    /// The last number that was given to a space.
    last_number: u64,
    /// Stands in for the shown one while there is no project, so that nothing has
    /// to handle a missing one. It has no tasks, so nothing can be asked about it.
    /// It is boxed, so that the state of the UI stays small.
    stand_in: Box<Space>,
}

impl Spaces {
    /// No project yet. Until there is one, what the user does is for `machine`.
    pub(crate) fn new(machine: MachineId) -> Self {
        let name: ProjectName = "none".parse().expect("the name is valid");
        let stand_in = Project {
            display_name: DisplayName::from(&name),
            name,
            git_dir: PathBuf::new(),
        };
        Self {
            all: Vec::new(),
            shown: 0,
            groups: Vec::new(),
            shown_group: None,
            last_number: 0,
            stand_in: Box::new(Space::new(0, machine, &stand_in, String::new())),
        }
    }

    /// Adds `project` after the others of `machine`, with `label` as its name for a person.
    /// Returns the number of its space.
    pub(crate) fn insert(&mut self, machine: MachineId, project: &Project, label: String) -> u64 {
        self.insert_at(usize::MAX, machine, project, label)
    }

    /// Adds `project` at `place` among those of `machine`, or after them if there are fewer. The
    /// shown project stays shown. Returns the number of its space.
    fn insert_at(
        &mut self,
        place: usize,
        machine: MachineId,
        project: &Project,
        label: String,
    ) -> u64 {
        self.last_number += 1;
        let number = self.last_number;
        let first = self
            .all
            .partition_point(|space| space.project.machine < machine);
        let end = self
            .all
            .partition_point(|space| space.project.machine <= machine);
        let place = first.saturating_add(place).min(end);
        if place <= self.shown && !self.all.is_empty() {
            self.shown += 1;
        }
        self.all
            .insert(place, Space::new(number, machine, project, label));
        number
    }

    /// Removes the space of `project`, which ends the thread that follows it. If it
    /// was shown, the one that takes its place is. Returns whether it was shown.
    pub(crate) fn remove(&mut self, project: &ProjectKey) -> bool {
        let Some(at) = self.all.iter().position(|space| space.project == *project) else {
            return false;
        };
        self.all.remove(at);
        let was_shown = at == self.shown;
        if at < self.shown {
            self.shown -= 1;
        }
        self.shown = self.shown.min(self.all.len().saturating_sub(1));
        was_shown
    }

    /// Makes the spaces of `machine` fit `projects`, which have their labels and are in their
    /// order: the label of a project that stays is made again, because it changes
    /// when another project with the same name comes or goes, a project that is
    /// not here yet is inserted at its place, and one that is gone is removed. What
    /// stays keeps its state and its number.
    pub(crate) fn fit(&mut self, machine: MachineId, projects: &[(Project, String)]) -> Fitted {
        let is_listed =
            |name: &ProjectName| projects.iter().any(|(project, _)| project.name == *name);
        let gone: Vec<ProjectKey> = self
            .all
            .iter()
            .map(|space| space.project.clone())
            .filter(|key| key.machine == machine && !is_listed(&key.name))
            .collect();
        let mut fitted = Fitted::default();
        for key in &gone {
            fitted.shown_is_gone |= self.remove(key);
        }
        if fitted.shown_is_gone {
            // The board of another project can be shown now, without having been gone to.
            self.choose_what_was_put_aside();
        }
        for (place, (project, label)) in projects.iter().enumerate() {
            let name = project.name.clone();
            let key = ProjectKey { machine, name };
            if let Some(space) = self.by_project_mut(&key) {
                space.take_names(project, label);
            } else {
                self.insert_at(place, machine, project, label.clone());
                let new = self.by_project(&key);
                fitted.added.extend(new.map(Space::to_follow));
            }
        }
        fitted
    }

    /// Shows the board of `project` alone. Returns whether there is such a project.
    pub(crate) fn show(&mut self, project: &ProjectKey) -> bool {
        let at = self.all.iter().position(|space| space.project == *project);
        if let Some(at) = at {
            self.choose_what_was_put_aside();
            self.shown = at;
            self.shown_group = None;
        }
        at.is_some()
    }

    /// Chooses again in each project what was chosen on its own board.
    fn choose_what_was_put_aside(&mut self) {
        for space in &mut self.all {
            if let Some(own) = space.own.take() {
                (space.selected, space.anchor) = (own.selected, own.anchor);
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.all.len()
    }

    /// The place of the shown space among the others.
    pub(crate) fn position(&self) -> usize {
        self.shown
    }

    /// The space at `place`.
    pub(crate) fn nth(&self, place: usize) -> Option<&Space> {
        self.all.get(place)
    }

    /// The space whose board is shown, or on that of a group the one of the project that what
    /// the user does is for.
    pub(crate) fn shown(&self) -> &Space {
        self.all.get(self.shown).unwrap_or(&*self.stand_in)
    }

    pub(crate) fn shown_mut(&mut self) -> &mut Space {
        self.all.get_mut(self.shown).unwrap_or(&mut *self.stand_in)
    }

    /// The space with the subscription `number`, if the project is still there.
    pub(crate) fn by_number_mut(&mut self, number: u64) -> Option<&mut Space> {
        self.all.iter_mut().find(|space| space.number == number)
    }

    pub(crate) fn by_project(&self, project: &ProjectKey) -> Option<&Space> {
        self.all.iter().find(|space| space.project == *project)
    }

    pub(crate) fn by_project_mut(&mut self, project: &ProjectKey) -> Option<&mut Space> {
        self.all.iter_mut().find(|space| space.project == *project)
    }

    /// The spaces in their order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Space> {
        self.all.iter()
    }
}

#[cfg(test)]
mod tests;
