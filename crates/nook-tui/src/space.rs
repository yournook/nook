//! What the UI knows of each registered project, and which one is shown.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::PathBuf;

use nook_core::project::{Project, ProjectName};
use nook_core::protocol::Response;
use nook_core::subscription::{LiveTasks, TaskOverview};
use nook_core::task::TaskId;

use crate::app::{Board, Group, Link};
use crate::details::Looked;
use crate::talk::Decided;

/// What the UI knows of one project: its tasks, how it stands with the daemon,
/// and what is chosen on its board.
#[derive(Debug)]
pub(crate) struct Space {
    /// The number of its subscription. It is unique in the life of the UI, so that
    /// a project that was removed and added again never gets what the thread of
    /// its first subscription tells.
    pub(crate) number: u64,
    pub(crate) project: ProjectName,
    /// The name of the project, as shown to a person.
    pub(crate) label: String,
    /// The folder of the repository: the parent of the Git directory if that is
    /// named `.git`, else the Git directory.
    #[allow(dead_code, reason = "the list of projects, in a later unit, shows it")]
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
    /// taken back.
    pub(crate) follow: Option<TaskId>,
    /// Whether the conversation of that task is to be opened.
    pub(crate) follow_talks: bool,
}

impl Space {
    fn new(number: u64, project: ProjectName, label: String, folder: PathBuf) -> Self {
        Self {
            number,
            project,
            label,
            folder,
            link: Link::Connecting,
            live: LiveTasks::default(),
            known: false,
            is_marked: false,
            selected: None,
            anchor: None,
            scroll: [0; 4],
            list_scroll: 0,
            looked: Looked::new(),
            decided: Decided::new(),
            starting: BTreeSet::new(),
            follow: None,
            follow_talks: false,
        }
    }

    pub(crate) fn board(&self) -> Board {
        Board::new(&self.live)
    }

    /// How many tasks are in each group.
    pub(crate) fn counts(&self) -> Counts {
        Counts::of(&self.live)
    }

    /// Takes in a message of the subscription. Returns whether a task now needs the
    /// user that did not before. The tasks that wait in the first snapshot are not
    /// new, so they do not count. This is the one place that compares what comes with
    /// what was known, for every kind of message.
    pub(crate) fn apply(&mut self, message: Response) -> bool {
        let before = self.waiting();
        let is_snapshot = matches!(message, Response::Snapshot { .. });
        self.live.apply(message);
        let entered = self.known && self.waiting().difference(&before).next().is_some();
        self.known |= is_snapshot;
        entered
    }

    /// The tasks that need the user.
    fn waiting(&self) -> BTreeSet<TaskId> {
        let tasks = self.live.tasks();
        let waiting = tasks.filter(|it| Group::of(it.task.state) == Some(Group::NeedsYou));
        waiting.map(|overview| overview.task.id).collect()
    }

    /// Makes the selection fit the tasks: the task that is followed is chosen once
    /// it is on the board, the selected task is followed wherever it goes, and if
    /// it leaves the board, the task at its place is chosen. Returns the task
    /// whose conversation is to be opened, if the user asked for one.
    pub(crate) fn sync(&mut self) -> Option<TaskId> {
        let is_open = |id: &TaskId| {
            let overview = self.live.task(*id);
            overview.is_some_and(|overview| !overview.task.state.is_closed())
        };
        let mut talk = None;
        if let Some(id) = self.follow.filter(is_open) {
            self.follow = None;
            self.select(id);
            talk = std::mem::take(&mut self.follow_talks).then_some(id);
        }
        self.keep_a_selection();
        talk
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

    /// The selected task.
    pub(crate) fn selected_task(&self) -> Option<&TaskOverview> {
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
            if let Some(group) = Group::of(overview.task.state) {
                counts[group.column()] += 1;
            }
        }
        Self(counts)
    }

    pub(crate) fn of_group(self, group: Group) -> usize {
        self.0[group.column()]
    }

    /// Whether no task is open.
    pub(crate) fn is_zero(self) -> bool {
        self.0.iter().all(|&count| count == 0)
    }
}

/// The projects in their order, and which one is shown.
#[derive(Debug)]
pub(crate) struct Spaces {
    all: Vec<Space>,
    /// The place of the shown one in `all`.
    shown: usize,
    /// The last number that was given to a space.
    last_number: u64,
    /// Stands in for the shown one while there is no project, so that nothing has
    /// to handle a missing one. It has no tasks, so nothing can be asked about it.
    /// It is boxed, so that the state of the UI stays small.
    stand_in: Box<Space>,
}

impl Spaces {
    /// No project yet. `name` is only the name of the space that stands in.
    pub(crate) fn new(name: ProjectName) -> Self {
        Self {
            all: Vec::new(),
            shown: 0,
            last_number: 0,
            stand_in: Box::new(Space::new(0, name, String::new(), PathBuf::new())),
        }
    }

    /// Adds `project` after the others, with `label` as its name for a person.
    /// Returns the number of its space.
    pub(crate) fn insert(&mut self, project: &Project, label: String) -> u64 {
        self.last_number += 1;
        let number = self.last_number;
        let git_dir = &project.git_dir;
        let folder = match git_dir.parent() {
            Some(parent) if git_dir.file_name() == Some(OsStr::new(".git")) => parent,
            _ => git_dir,
        };
        let space = Space::new(number, project.name.clone(), label, folder.to_owned());
        self.all.push(space);
        number
    }

    /// Removes the space of `project`. If it was shown, the one that takes its
    /// place is.
    #[cfg(test)]
    pub(crate) fn remove(&mut self, project: &ProjectName) {
        let Some(at) = self.all.iter().position(|space| space.project == *project) else {
            return;
        };
        self.all.remove(at);
        if at < self.shown {
            self.shown -= 1;
        }
        self.shown = self.shown.min(self.all.len().saturating_sub(1));
    }

    /// Shows `project`. Returns whether there is such a project.
    pub(crate) fn show(&mut self, project: &ProjectName) -> bool {
        let at = self.all.iter().position(|space| space.project == *project);
        if let Some(at) = at {
            self.shown = at;
        }
        at.is_some()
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

    /// The space whose board is shown.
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

    pub(crate) fn by_project(&self, project: &ProjectName) -> Option<&Space> {
        self.all.iter().find(|space| space.project == *project)
    }

    pub(crate) fn by_project_mut(&mut self, project: &ProjectName) -> Option<&mut Space> {
        self.all.iter_mut().find(|space| space.project == *project)
    }

    /// The spaces in their order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Space> {
        self.all.iter()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nook_core::project::{DisplayName, Project, ProjectName};

    use super::Spaces;

    pub(crate) fn project(name: &str, git_dir: &str) -> Project {
        let name: ProjectName = name.parse().unwrap();
        Project {
            display_name: DisplayName::from(&name),
            name,
            git_dir: git_dir.into(),
        }
    }

    fn spaces(names: &[&str]) -> Spaces {
        let mut spaces = Spaces::new("none".parse().unwrap());
        for name in names {
            spaces.insert(
                &project(name, &format!("/code/{name}/.git")),
                (*name).to_owned(),
            );
        }
        spaces
    }

    fn shown(spaces: &Spaces) -> &str {
        spaces.shown().project.as_str()
    }

    #[test]
    fn the_first_project_is_shown_and_the_spaces_keep_the_order_of_adding() {
        let spaces = spaces(&["api", "web", "docs"]);

        assert_eq!(shown(&spaces), "api");
        let names: Vec<_> = spaces.iter().map(|space| space.project.as_str()).collect();
        assert_eq!(names, ["api", "web", "docs"]);
    }

    #[test]
    fn each_space_has_a_number_of_its_own_that_is_not_given_again() {
        let mut spaces = spaces(&["api", "web"]);
        let numbers: Vec<_> = spaces.iter().map(|space| space.number).collect();
        assert_eq!(numbers, [1, 2]);

        spaces.remove(&"web".parse().unwrap());
        let again = spaces.insert(&project("web", "/code/web/.git"), "web".to_owned());

        assert_eq!(again, 3, "a project that is added again is a new space");
        assert!(spaces.by_number_mut(2).is_none());
        assert!(spaces.by_number_mut(again).is_some());
    }

    #[test]
    fn the_folder_is_the_parent_of_a_git_directory_called_dot_git_and_else_the_git_directory() {
        let mut spaces = Spaces::new("none".parse().unwrap());
        spaces.insert(&project("api", "/code/api/.git"), "api".to_owned());
        spaces.insert(&project("bare", "/code/bare.git"), "bare".to_owned());

        let folders: Vec<_> = spaces.iter().map(|space| space.folder.as_path()).collect();

        assert_eq!(
            folders,
            [Path::new("/code/api"), Path::new("/code/bare.git")]
        );
    }

    #[test]
    fn a_project_is_shown_by_its_name_and_an_unknown_name_changes_nothing() {
        let mut spaces = spaces(&["api", "web"]);

        assert!(spaces.show(&"web".parse().unwrap()));
        assert_eq!(shown(&spaces), "web");
        assert!(!spaces.show(&"nope".parse().unwrap()));
        assert_eq!(shown(&spaces), "web");
    }

    #[test]
    fn spaces_are_found_by_number_and_by_project() {
        let mut spaces = spaces(&["api", "web"]);
        let web: ProjectName = "web".parse().unwrap();

        assert_eq!(spaces.by_number_mut(2).unwrap().project, web);
        assert_eq!(spaces.by_project(&web).unwrap().number, 2);
        assert!(spaces.by_project_mut(&web).is_some());
        assert!(spaces.by_project(&"nope".parse().unwrap()).is_none());
        assert!(spaces.by_number_mut(9).is_none());
    }

    #[test]
    fn removing_the_shown_project_shows_the_one_that_takes_its_place() {
        let mut spaces = spaces(&["api", "web", "docs"]);
        spaces.show(&"web".parse().unwrap());

        spaces.remove(&"web".parse().unwrap());
        assert_eq!(shown(&spaces), "docs");
        spaces.remove(&"docs".parse().unwrap());
        assert_eq!(shown(&spaces), "api");
        spaces.remove(&"nope".parse().unwrap());
        assert_eq!(shown(&spaces), "api");
    }

    #[test]
    fn removing_a_project_before_the_shown_one_keeps_the_shown_one() {
        let mut spaces = spaces(&["api", "web", "docs"]);
        spaces.show(&"docs".parse().unwrap());

        spaces.remove(&"api".parse().unwrap());

        assert_eq!(shown(&spaces), "docs");
    }

    #[test]
    fn with_no_project_an_empty_space_stands_in_and_has_no_task() {
        let mut spaces = spaces(&["api"]);
        spaces.remove(&"api".parse().unwrap());

        assert_eq!(spaces.iter().count(), 0);
        assert!(spaces.shown().live.tasks().next().is_none());
        assert!(spaces.shown_mut().board().is_empty());
        assert_eq!(spaces.shown().selected, None);
    }
}
