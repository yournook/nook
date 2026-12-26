//! What the UI knows of each registered project, and which one is shown.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nook_core::project::{DisplayName, Project, ProjectName};
use nook_core::protocol::{GroupId, Response};
use nook_core::subscription::LiveTasks;
use nook_core::task::{Task, TaskId};

use crate::app::{Board, Group, Link};
use crate::card::{Standing, needs_you};
use crate::details::Looked;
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

/// What a thread needs to follow the project of a space.
#[derive(Debug)]
pub(crate) struct ToFollow {
    /// The number of the space, which marks everything that the thread tells.
    pub(crate) number: u64,
    pub(crate) project: ProjectName,
    /// Whether the space is gone. A thread for which that is true ends and does
    /// not come back, also if the same project is added again: that is a new space.
    pub(crate) gone: Arc<AtomicBool>,
}

/// What the UI knows of one project: its tasks, how it stands with the daemon,
/// and what is chosen on its board.
#[derive(Debug)]
pub(crate) struct Space {
    /// The number of its subscription. It is unique in the life of the UI, so that
    /// a project that was removed and added again never gets what the thread of
    /// its first subscription tells.
    pub(crate) number: u64,
    pub(crate) project: ProjectName,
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
    /// The first card that is shown of each column.
    pub(crate) scroll: [usize; 4],
    /// The first row that is shown of the list.
    pub(crate) list_scroll: usize,
    pub(crate) looked: Looked,
    pub(crate) decided: Decided,
    /// The tasks about which the daemon was asked to start a conversation, until it
    /// answers.
    pub(crate) starting: BTreeSet<TaskId>,
    /// The dropped or cleaned tasks for whose waiting ones the daemon was asked something, until
    /// it answers, and whether the user wants to see them.
    pub(crate) behind_asked: BTreeMap<TaskId, bool>,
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
    fn new(number: u64, project: &Project, label: String) -> Self {
        Self {
            number,
            project: project.name.clone(),
            label,
            display_name: project.display_name.to_string(),
            folder: folder_of(project),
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
            behind_asked: BTreeMap::new(),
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
        let waiting = tasks.filter(|it| needs_you(it));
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

    /// Chooses the task that is followed once it is on the board. Returns it, and whether its
    /// conversation is to be opened.
    pub(crate) fn choose_followed(&mut self) -> Option<(TaskId, bool)> {
        let is_open = |(id, _): &(TaskId, bool)| {
            let overview = self.live.task(*id);
            overview.is_some_and(|overview| !overview.state.is_closed())
        };
        let (id, talks) = self.follow.filter(is_open)?;
        self.follow = None;
        self.select(id);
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
            if let Some(group) = Standing::of(overview).group {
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

/// The projects in their order, and which one is shown.
#[derive(Debug)]
pub(crate) struct Spaces {
    all: Vec<Space>,
    /// The place of the shown one in `all`. While the board of a group is shown, it is the
    /// project of the chosen card.
    pub(crate) shown: usize,
    pub(crate) groups: Vec<GroupSpace>,
    /// The group whose board is shown, if it is not that of one project.
    pub(crate) shown_group: Option<GroupId>,
    /// The last number that was given to a space.
    last_number: u64,
    /// Stands in for the shown one while there is no project, so that nothing has
    /// to handle a missing one. It has no tasks, so nothing can be asked about it.
    /// It is boxed, so that the state of the UI stays small.
    stand_in: Box<Space>,
}

impl Spaces {
    /// No project yet.
    pub(crate) fn new() -> Self {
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
            stand_in: Box::new(Space::new(0, &stand_in, String::new())),
        }
    }

    /// Adds `project` after the others, with `label` as its name for a person.
    /// Returns the number of its space.
    pub(crate) fn insert(&mut self, project: &Project, label: String) -> u64 {
        self.insert_at(self.all.len(), project, label)
    }

    /// Adds `project` at `place`, or after the others if there are fewer. The shown
    /// project stays shown. Returns the number of its space.
    fn insert_at(&mut self, place: usize, project: &Project, label: String) -> u64 {
        self.last_number += 1;
        let number = self.last_number;
        let place = place.min(self.all.len());
        if place <= self.shown && !self.all.is_empty() {
            self.shown += 1;
        }
        self.all.insert(place, Space::new(number, project, label));
        number
    }

    /// Removes the space of `project`, which ends the thread that follows it. If it
    /// was shown, the one that takes its place is. Returns whether it was shown.
    pub(crate) fn remove(&mut self, project: &ProjectName) -> bool {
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

    /// Makes the spaces fit `projects`, which have their labels and are in their
    /// order: the label of a project that stays is made again, because it changes
    /// when another project with the same name comes or goes, a project that is
    /// not here yet is inserted at its place, and one that is gone is removed. What
    /// stays keeps its state and its number.
    pub(crate) fn fit(&mut self, projects: &[(Project, String)]) -> Fitted {
        let is_listed =
            |name: &ProjectName| projects.iter().any(|(project, _)| project.name == *name);
        let gone: Vec<ProjectName> = self
            .all
            .iter()
            .map(|space| space.project.clone())
            .filter(|name| !is_listed(name))
            .collect();
        let mut fitted = Fitted::default();
        for name in &gone {
            fitted.shown_is_gone |= self.remove(name);
        }
        for (place, (project, label)) in projects.iter().enumerate() {
            if let Some(space) = self.by_project_mut(&project.name) {
                space.take_names(project, label);
            } else {
                self.insert_at(place, project, label.clone());
                let new = self.by_project(&project.name);
                fitted.added.extend(new.map(Space::to_follow));
            }
        }
        fitted
    }

    /// Shows the board of `project` alone. Returns whether there is such a project.
    pub(crate) fn show(&mut self, project: &ProjectName) -> bool {
        let at = self.all.iter().position(|space| space.project == *project);
        if let Some(at) = at {
            self.shown = at;
            self.shown_group = None;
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

    /// The space whose board is shown, or on that of a group the one of the project that what
    /// the user does is for.
    pub(crate) fn shown(&self) -> &Space {
        self.all.get(self.shown).unwrap_or(&*self.stand_in)
    }

    pub(crate) fn shown_mut(&mut self) -> &mut Space {
        self.all.get_mut(self.shown).unwrap_or(&mut *self.stand_in)
    }

    /// The space with the subscription `number`, if the project is still there.
    pub(crate) fn by_number(&self, number: u64) -> Option<&Space> {
        self.all.iter().find(|space| space.number == number)
    }

    /// The same as [`Self::by_number`], to change it.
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
    use std::sync::atomic::Ordering;

    use nook_core::project::{DisplayName, Project, ProjectName};
    use nook_core::task::TaskId;

    use super::{Space, Spaces};

    pub(crate) fn project(name: &str, git_dir: &str) -> Project {
        let name: ProjectName = name.parse().unwrap();
        Project {
            display_name: DisplayName::from(&name),
            name,
            git_dir: git_dir.into(),
        }
    }

    fn spaces(names: &[&str]) -> Spaces {
        let mut spaces = Spaces::new();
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
        let mut spaces = Spaces::new();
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

    /// The projects with their labels, as the registry lists them.
    fn listed(names: &[(&str, &str)]) -> Vec<(Project, String)> {
        let make = |(name, label): &(&str, &str)| {
            let project = project(name, &format!("/code/{name}/.git"));
            (project, (*label).to_owned())
        };
        names.iter().map(make).collect()
    }

    fn labels(spaces: &Spaces) -> Vec<(&str, &str)> {
        let all = spaces.iter();
        all.map(|space| (space.project.as_str(), space.label.as_str()))
            .collect()
    }

    #[test]
    fn fitting_keeps_what_stays_and_inserts_what_is_new_at_its_place_and_removes_what_is_gone() {
        let mut spaces = spaces(&["api", "docs", "old"]);
        spaces.show(&"docs".parse().unwrap());
        let docs = spaces.shown_mut();
        docs.select(TaskId::new(7).unwrap());
        docs.scroll = [1, 2, 3, 4];

        let fitted = spaces.fit(&listed(&[
            ("api", "api"),
            ("web", "web"),
            ("docs", "docs"),
            ("blog", "blog"),
        ]));

        assert_eq!(
            labels(&spaces),
            [
                ("api", "api"),
                ("web", "web"),
                ("docs", "docs"),
                ("blog", "blog")
            ]
        );
        assert_eq!(shown(&spaces), "docs", "the shown project stays shown");
        assert!(!fitted.shown_is_gone);
        assert_eq!(spaces.shown().selected, Some(TaskId::new(7).unwrap()));
        assert_eq!(spaces.shown().scroll, [1, 2, 3, 4]);
        let numbers: Vec<_> = spaces.iter().map(|space| space.number).collect();
        assert_eq!(numbers, [1, 4, 2, 5], "what stays keeps its number");
        let added: Vec<_> = fitted.added.iter().map(|it| it.number).collect();
        assert_eq!(added, [4, 5]);
        assert!(spaces.by_project(&"old".parse().unwrap()).is_none());
    }

    #[test]
    fn fitting_makes_the_labels_again_because_they_change_when_another_project_has_the_name() {
        let mut spaces = spaces(&["api", "web"]);

        spaces.fit(&listed(&[
            ("api", "shop (/code/api)"),
            ("web", "shop (/code/web)"),
        ]));

        assert_eq!(
            labels(&spaces),
            [("api", "shop (/code/api)"), ("web", "shop (/code/web)")]
        );
        spaces.fit(&listed(&[("api", "shop"), ("web", "blog")]));
        assert_eq!(labels(&spaces), [("api", "shop"), ("web", "blog")]);
    }

    #[test]
    fn fitting_takes_in_the_folder_of_a_project_that_was_relocated() {
        let mut spaces = spaces(&["api"]);
        for (git_dir, folder) in [
            ("/moved/api/.git", "/moved/api"),
            ("/bare/api.git", "/bare/api.git"),
        ] {
            let mut projects = listed(&[("api", "api")]);
            projects[0].0.git_dir = git_dir.into();
            spaces.fit(&projects);
            assert_eq!(spaces.shown().folder, std::path::Path::new(folder));
        }
    }

    #[test]
    fn fitting_tells_when_the_shown_project_is_gone_and_shows_the_one_in_its_place() {
        let mut spaces = spaces(&["api", "web", "docs"]);
        spaces.show(&"web".parse().unwrap());

        let fitted = spaces.fit(&listed(&[("api", "api"), ("docs", "docs")]));

        assert!(fitted.shown_is_gone);
        assert_eq!(shown(&spaces), "docs");
        let fitted = spaces.fit(&listed(&[("api", "api")]));
        assert!(fitted.shown_is_gone);
        assert_eq!(shown(&spaces), "api");
        let fitted = spaces.fit(&[]);
        assert!(fitted.shown_is_gone && spaces.is_empty());
        assert!(spaces.shown().live.tasks().next().is_none());
    }

    #[test]
    fn a_project_that_comes_before_the_shown_one_does_not_change_which_is_shown() {
        let mut spaces = spaces(&["web", "docs"]);
        spaces.show(&"docs".parse().unwrap());

        spaces.fit(&listed(&[("api", "api"), ("web", "web"), ("docs", "docs")]));

        assert_eq!(shown(&spaces), "docs");
        assert_eq!(spaces.position(), 2);
    }

    #[test]
    fn the_first_project_that_is_added_is_shown() {
        let mut spaces = Spaces::new();

        let fitted = spaces.fit(&listed(&[("api", "api")]));

        assert_eq!(shown(&spaces), "api");
        assert_eq!(fitted.added.len(), 1);
    }

    #[test]
    fn the_thread_of_a_space_is_told_when_the_space_goes_and_not_before() {
        let mut spaces = spaces(&["api", "web"]);
        let follow = |spaces: &Spaces, name: &str| {
            let space = spaces.by_project(&name.parse().unwrap());
            space.map(Space::to_follow).unwrap().gone
        };
        let (api, web) = (follow(&spaces, "api"), follow(&spaces, "web"));
        assert!(!api.load(Ordering::Acquire) && !web.load(Ordering::Acquire));

        spaces.fit(&listed(&[("api", "api")]));

        assert!(web.load(Ordering::Acquire));
        assert!(!api.load(Ordering::Acquire));
        // The same project, added again, is a new space with a flag of its own.
        let fitted = spaces.fit(&listed(&[("api", "api"), ("web", "web")]));
        let again = &fitted.added[0];
        assert!(!again.gone.load(Ordering::Acquire));
        assert!(web.load(Ordering::Acquire), "the old thread stays told");
        assert_eq!(again.number, 3);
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
