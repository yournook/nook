use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::PathBuf;

use nook_protocol::board::{Board, Group};
use nook_protocol::event::Event;
use nook_protocol::project::{DisplayName, Project, ProjectName};
use nook_protocol::protocol::Response;
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::{Task, TaskId, TaskState};

use crate::app::Link;
use crate::machine::{MachineGroup, MachineId, ProjectKey};
use crate::project_group::GroupSpace;
use crate::seen::JustSeen;
use crate::talk::Decided;

#[derive(Debug, Clone, Copy)]
struct Choice {
    selected: Option<TaskId>,
    anchor: Option<(Group, usize)>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Space {
    /// Unique in the life of the UI, so that a project that was removed and added again never gets
    /// what the daemon still told of the first one.
    pub(crate) number: u64,
    pub(crate) project: ProjectKey,
    /// The display name, and the folder after it if another project has the same one.
    pub(crate) label: String,
    pub(crate) display_name: String,
    /// The parent of the Git directory if that is named `.git`, else the Git directory.
    pub(crate) folder: PathBuf,
    pub(crate) link: Link,
    pub(crate) live: LiveTasks,
    /// When this was up to date last, or `None` before the first snapshot.
    needed: Option<BTreeSet<TaskId>>,
    /// Whether a task began to need the user since the board was last open.
    pub(crate) is_marked: bool,
    pub(crate) selected: Option<TaskId>,
    /// Where the selected task was, to choose the one that takes its place if it leaves the board.
    anchor: Option<(Group, usize)>,
    /// What was chosen on its own board, while the board of its group is shown. Meanwhile,
    /// `selected` follows the board of the group.
    own: Option<Choice>,
    pub(crate) scroll: [usize; 4],
    pub(crate) list_scroll: usize,
    pub(crate) just_seen: JustSeen,
    pub(crate) decided: Decided,
    /// Those about which the daemon has not answered yet.
    pub(crate) starting: BTreeSet<TaskId>,
    /// The task to choose once it is on the board, and whether its conversation is to be opened.
    pub(crate) follow: Option<(TaskId, bool)>,
}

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
            needed: None,
            is_marked: false,
            selected: None,
            anchor: None,
            own: None,
            scroll: [0; 4],
            list_scroll: 0,
            just_seen: JustSeen::new(),
            decided: Decided::new(),
            starting: BTreeSet::new(),
            follow: None,
        }
    }

    fn take_names(&mut self, project: &Project, label: &str) {
        label.clone_into(&mut self.label);
        self.display_name = project.display_name.to_string();
        self.folder = folder_of(project);
    }

    pub(crate) fn board(&self) -> Board {
        Board::new(&self.live)
    }

    pub(crate) fn counts(&self) -> Counts {
        Counts::of(&self.live)
    }

    /// Returns the tasks that now need the user and did not before. Those that wait in the first
    /// snapshot do not count. After a lost connection, only what became of the tasks meanwhile
    /// counts, once all of it has come.
    pub(crate) fn apply(&mut self, message: Response) -> BTreeSet<TaskId> {
        // The slots come once everything that was missed has come.
        if matches!(message, Response::Snapshot(_) | Response::Slots(_)) {
            self.link = Link::Live;
        }
        self.live.apply(message);
        if self.link != Link::Live {
            return BTreeSet::new();
        }
        let now = self.waiting();
        let entered = { self.needed.as_ref() }.map_or_else(BTreeSet::new, |before| &now - before);
        self.needed = Some(now);
        entered
    }

    /// The task that Nook has merged by itself, if the next message closes it for that.
    pub(crate) fn merges_now(&self, message: &Response) -> Option<TaskId> {
        let Response::Event(recorded) = message else {
            return None;
        };
        let Event::StateChanged(change) = &recorded.event else {
            return None;
        };
        let task = self.live.task(recorded.task)?;
        (change.to == TaskState::Merged && task.was_merged_by_nook()).then_some(task.id)
    }

    fn waiting(&self) -> BTreeSet<TaskId> {
        let tasks = self.live.tasks();
        let waiting = tasks.filter(|it| it.needs_person());
        waiting.map(|overview| overview.id).collect()
    }

    /// The selected task is followed wherever it goes, and if it leaves the board, the task at its
    /// place is chosen. Returns the task whose conversation is to be opened.
    pub(crate) fn sync(&mut self) -> Option<TaskId> {
        let followed = self.choose_followed();
        self.keep_a_selection();
        followed.and_then(|(id, talks)| talks.then_some(id))
    }

    /// Also on its own board if what was chosen there was put aside. Returns the task, and whether
    /// its conversation is to be opened.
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

    pub(crate) fn selected_task(&self) -> Option<&Task> {
        self.selected.and_then(|id| self.live.task(id))
    }
}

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

    pub(crate) fn plus(self, other: Self) -> Self {
        Self(std::array::from_fn(|at| self.0[at] + other.0[at]))
    }

    pub(crate) fn is_zero(self) -> bool {
        self.0.iter().all(|&count| count == 0)
    }
}

/// In their order, those of each machine together.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Spaces {
    all: Vec<Space>,
    /// The place in `all`. While the board of a group is shown, it is the project of the chosen
    /// card.
    pub(crate) shown: usize,
    pub(crate) groups: Vec<GroupSpace>,
    pub(crate) shown_group: Option<MachineGroup>,
    last_number: u64,
    /// Stands in while there is no project, so that nothing has to handle a missing one. It has no
    /// tasks, so nothing can be asked about it. It is boxed, so that the state of the UI stays
    /// small.
    stand_in: Box<Space>,
}

impl Spaces {
    /// Until there is a project, what the user does is for `machine`.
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

    /// Returns the number of its space.
    pub(crate) fn insert(&mut self, machine: MachineId, project: &Project, label: String) -> u64 {
        self.insert_at(usize::MAX, machine, project, label)
    }

    /// After those of `machine` if there are fewer. The shown project stays shown. Returns the
    /// number of its space.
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

    /// The label of a project that stays is made again, because it changes when another project
    /// with the same name comes or goes. What stays keeps its state and its number. Returns whether
    /// the shown project is gone.
    pub(crate) fn fit(&mut self, machine: MachineId, projects: &[(Project, String)]) -> bool {
        let stays = |space: &Space| {
            let ProjectKey { machine: of, name } = &space.project;
            *of != machine || projects.iter().any(|(project, _)| project.name == *name)
        };
        let shown_is_gone = self.all.get(self.shown).is_some_and(|space| !stays(space));
        let before = self.all.iter().take(self.shown);
        let before = before.filter(|space| stays(space)).count();
        self.all.retain(stays);
        self.shown = before.min(self.all.len().saturating_sub(1));
        if shown_is_gone {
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
            }
        }
        shown_is_gone
    }

    pub(crate) fn show(&mut self, project: &ProjectKey) -> bool {
        let at = self.all.iter().position(|space| space.project == *project);
        if let Some(at) = at {
            self.choose_what_was_put_aside();
            self.shown = at;
            self.shown_group = None;
        }
        at.is_some()
    }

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

    pub(crate) fn position(&self) -> usize {
        self.shown
    }

    pub(crate) fn nth(&self, place: usize) -> Option<&Space> {
        self.all.get(place)
    }

    pub(crate) fn shown(&self) -> &Space {
        self.all.get(self.shown).unwrap_or(&*self.stand_in)
    }

    pub(crate) fn shown_mut(&mut self) -> &mut Space {
        self.all.get_mut(self.shown).unwrap_or(&mut *self.stand_in)
    }

    pub(crate) fn by_number_mut(&mut self, number: u64) -> Option<&mut Space> {
        self.all.iter_mut().find(|space| space.number == number)
    }

    pub(crate) fn by_project(&self, project: &ProjectKey) -> Option<&Space> {
        self.all.iter().find(|space| space.project == *project)
    }

    pub(crate) fn by_project_mut(&mut self, project: &ProjectKey) -> Option<&mut Space> {
        self.all.iter_mut().find(|space| space.project == *project)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Space> {
        self.all.iter()
    }
}

#[cfg(test)]
mod tests;
