//! Groups of projects, and the numbers that choose a group or a project.

use std::cmp::Reverse;
use std::time::{Duration, SystemTime};

use nook_protocol::board::{Board, Group};
use nook_protocol::lead::LeadOf;
use nook_protocol::project::{Project, ProjectName};
use nook_protocol::protocol::{GroupId, GroupName, ProjectGroup, ProjectList};
use nook_protocol::task::{Task, TaskId};
use nook_words::say;

use crate::app::{App, Bottom};
use crate::keys::fill;
use crate::last::Last;
use crate::machine::{MachineGroup, MachineId, ProjectKey};
use crate::space::{Counts, Space, Spaces};

/// A digit that is typed later begins a new number.
const DIGITS_GO_ON: Duration = Duration::from_secs(2);

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Digits {
    number: String,
    /// Only a digit that is typed the same way goes on.
    with_ctrl: bool,
    /// Whether they went from another board to that of a group, which the user may only pass on the
    /// way to a project.
    passes: bool,
    /// Of a number that nothing has, it is when the last digit was typed that something had, or
    /// else the first, so that a new number is not held up.
    at: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    Project(ProjectKey),
    Group(MachineGroup),
}

impl From<ProjectKey> for Entry {
    fn from(project: ProjectKey) -> Self {
        Self::Project(project)
    }
}

impl From<MachineGroup> for Entry {
    fn from(group: MachineGroup) -> Self {
        Self::Group(group)
    }
}

impl Entry {
    pub(crate) fn machine(&self) -> MachineId {
        match self {
            Self::Project(project) => project.machine,
            Self::Group(group) => group.machine,
        }
    }

    pub(crate) fn lead(&self) -> LeadOf {
        match self {
            Self::Project(project) => LeadOf::Project(project.name.clone()),
            Self::Group(group) => LeadOf::Group(group.id.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Card {
    pub(crate) space: u64,
    pub(crate) task: TaskId,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct GroupSpace {
    pub(crate) id: MachineGroup,
    pub(crate) name: GroupName,
    /// There is at least one.
    pub(crate) members: Vec<ProjectKey>,
    is_folded: bool,
    selected: Option<Card>,
    /// Where the selected card was, to choose the one that takes its place.
    anchor: Option<(Group, usize)>,
    /// The first card that is shown of each column.
    scroll: [usize; 4],
    list_scroll: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryRow {
    pub(crate) entry: Entry,
    /// `None` beyond nine entries, or nine projects in a group.
    pub(crate) number: Option<u8>,
    pub(crate) is_member: bool,
}

impl Spaces {
    pub(crate) fn groups(&self) -> &[GroupSpace] {
        &self.groups
    }

    pub(crate) fn group(&self, id: &MachineGroup) -> Option<&GroupSpace> {
        self.groups.iter().find(|group| group.id == *id)
    }

    fn group_mut(&mut self, id: &MachineGroup) -> Option<&mut GroupSpace> {
        self.groups.iter_mut().find(|group| group.id == *id)
    }

    pub(crate) fn group_of(&self, project: &ProjectKey) -> Option<&GroupSpace> {
        let mut groups = self.groups.iter();
        groups.find(|group| group.members.contains(project))
    }

    pub(crate) fn shown_group(&self) -> Option<&GroupSpace> {
        self.group(self.shown_group.as_ref()?)
    }

    pub(crate) fn shown_group_has(&self, entry: &Entry) -> bool {
        let members = self.shown_group().map(|group| &group.members);
        matches!((members, entry), (Some(members), Entry::Project(it)) if members.contains(it))
    }

    fn shown_group_mut(&mut self) -> Option<&mut GroupSpace> {
        let id = self.shown_group.clone()?;
        self.group_mut(&id)
    }

    pub(crate) fn shown_entry(&self) -> Entry {
        match &self.shown_group {
            Some(id) => Entry::Group(id.clone()),
            None => Entry::Project(self.shown().project.clone()),
        }
    }

    pub(crate) fn has(&self, entry: &Entry) -> bool {
        match entry {
            Entry::Project(project) => self.by_project(project).is_some(),
            Entry::Group(id) => self.group(id).is_some(),
        }
    }

    pub(crate) fn spaces_of(&self, entry: &Entry) -> Vec<&Space> {
        let group = match entry {
            Entry::Project(project) => return self.by_project(project).into_iter().collect(),
            Entry::Group(id) => self.group(id),
        };
        let members = group.into_iter().flat_map(|group| &group.members);
        members.filter_map(|it| self.by_project(it)).collect()
    }

    pub(crate) fn on_the_board(&self) -> Vec<&Space> {
        self.spaces_of(&self.shown_entry())
    }

    pub(crate) fn board(&self) -> Board<Card> {
        let spaces = self.on_the_board();
        let cards = spaces.iter().enumerate().flat_map(|(place, space)| {
            let card = |task| Card {
                space: space.number,
                task,
            };
            let tasks = space.live.tasks();
            tasks.map(move |overview| (place, card(overview.id), overview))
        });
        Board::of(cards)
    }

    pub(crate) fn closed(&self) -> Vec<(Card, &Task)> {
        let mut all = Vec::new();
        for space in self.on_the_board() {
            let tasks = space.live.tasks();
            let closed = tasks.filter(|overview| overview.state.is_closed());
            all.extend(closed.map(|overview| {
                let (space, task) = (space.number, overview.id);
                (Card { space, task }, overview)
            }));
        }
        all.sort_by_key(|(card, overview)| {
            let project = self.iter().position(|space| space.number == card.space);
            let last_first = Reverse(overview.state_since);
            (last_first, project, Reverse(overview.id))
        });
        all
    }

    pub(crate) fn find(&self, card: Card) -> Option<(&Space, &Task)> {
        let space = self.iter().find(|space| space.number == card.space)?;
        Some((space, space.live.task(card.task)?))
    }

    pub(crate) fn selected(&self) -> Option<Card> {
        if let Some(group) = self.shown_group() {
            return group.selected;
        }
        let space = self.shown();
        space.selected.map(|task| Card {
            space: space.number,
            task,
        })
    }

    pub(crate) fn project_chosen_in(&self, entry: &Entry) -> Option<&Space> {
        let Entry::Group(id) = entry else {
            return None;
        };
        let card = self.group(id)?.selected?;
        let mut spaces = self.spaces_of(entry).into_iter();
        spaces.find(|space| space.number == card.space)
    }

    pub(crate) fn select(&mut self, card: Card) {
        self.turn_to(card.space);
        self.shown_mut().select(card.task);
        let anchor = self.board().position(card);
        if let Some(group) = self.shown_group_mut() {
            (group.selected, group.anchor) = (Some(card), anchor);
        }
    }

    /// Makes this project the one that what the user does is for. The same board stays shown.
    pub(crate) fn turn_to(&mut self, number: u64) {
        let at = self.iter().position(|space| space.number == number);
        self.shown = at.unwrap_or(self.shown);
    }

    pub(crate) fn show_entry(&mut self, entry: &Entry) {
        let id = match entry {
            Entry::Project(project) => {
                self.show(project);
                return;
            }
            Entry::Group(id) => id,
        };
        let Some(group) = self.group(id) else {
            return;
        };
        let spaces = self.spaces_of(entry);
        let is_in = |number: &u64| spaces.iter().any(|space| space.number == *number);
        let chosen = group.selected.map(|card| card.space).filter(is_in);
        let number = chosen
            .or(Some(self.shown().number).filter(is_in))
            .or(spaces.first().map(|space| space.number));
        self.shown_group = Some(id.clone());
        if let Some(number) = number {
            self.turn_to(number);
        }
    }

    fn go_on_without_the_group(&mut self) {
        self.shown_mut().keep_choice();
        self.shown_group = None;
    }

    /// Begins with the board of `here`, or else with what `last` says, or else with the first
    /// project.
    pub(crate) fn begin(
        &mut self,
        machine: MachineId,
        here: Option<&ProjectName>,
        last: Option<&Last>,
    ) {
        let key = |name: &ProjectName| ProjectKey {
            machine,
            name: name.clone(),
        };
        if let Some(last) = last {
            self.show(&key(&last.project));
            let group = |id| MachineGroup { machine, id };
            if let Some(id) = last.group.clone().map(group) {
                self.show_entry(&Entry::Group(id));
            }
            for id in last.folded.iter().cloned().map(group) {
                self.fold(&id, true);
            }
        }
        if let Some(project) = here {
            self.show(&key(project));
        }
    }

    /// If the project that what the user does is for `stays`, only a task of it that is followed is
    /// chosen. Returns the task whose conversation is to be opened.
    pub(crate) fn sync_group(&mut self, stays: bool) -> Option<TaskId> {
        let shown = self.shown().number;
        let spaces = self.on_the_board().into_iter();
        let numbers: Vec<u64> = spaces.map(|space| space.number).collect();
        for &number in &numbers {
            if let Some(space) = self.by_number_mut(number) {
                space.put_choice_aside();
            }
        }
        for number in { numbers.into_iter() }.filter(|&number| !stays || number == shown) {
            let space = self.by_number_mut(number);
            let followed = space.and_then(Space::choose_followed);
            if let Some((task, talks)) = followed {
                self.select(Card {
                    space: number,
                    task,
                });
                return talks.then_some(task);
            }
        }
        let group = self.shown_group().filter(|_| !stays)?;
        let board = self.board();
        let place = { group.selected }
            .and_then(|card| board.position(card))
            .or_else(|| board.near(group.anchor?));
        let card = place.map(|(group, at)| board.column(group)[at]);
        if let Some(card) = card.or_else(|| board.first()) {
            self.select(card);
        } else {
            self.shown_mut().selected = None;
            if let Some(group) = self.shown_group_mut() {
                group.selected = None;
            }
        }
        None
    }

    /// The first card that is shown of each column, and the first row of the list.
    pub(crate) fn scrolls_mut(&mut self) -> (&mut [usize; 4], &mut usize) {
        if self.shown_group().is_none() {
            let space = self.shown_mut();
            return (&mut space.scroll, &mut space.list_scroll);
        }
        let group = self.shown_group_mut().expect("it was found");
        (&mut group.scroll, &mut group.list_scroll)
    }

    /// Returns the name of the shown group if it is gone. The project of its chosen card is shown
    /// then.
    pub(crate) fn take_groups(
        &mut self,
        machine: MachineId,
        groups: &[ProjectGroup],
    ) -> Option<GroupName> {
        let all = std::mem::take(&mut self.groups).into_iter();
        let (mut before, others) = all.partition::<Vec<_>, _>(|it| it.id.machine == machine);
        self.groups = others;
        for group in groups {
            let names = group.projects.iter().cloned();
            let members: Vec<_> = { names.map(|name| ProjectKey { machine, name }) }
                .filter(|it| self.by_project(it).is_some())
                .collect();
            if members.is_empty() {
                continue;
            }
            let name = group.name.clone();
            let known = before.iter().position(|it| it.id.id == group.id);
            self.groups.push(match known {
                Some(at) => GroupSpace {
                    name,
                    members,
                    ..before.remove(at)
                },
                None => GroupSpace {
                    id: MachineGroup {
                        machine,
                        id: group.id.clone(),
                    },
                    name,
                    members,
                    is_folded: false,
                    selected: None,
                    anchor: None,
                    scroll: [0; 4],
                    list_scroll: 0,
                },
            });
        }
        let id = self.shown_group.clone()?;
        let gone = before.into_iter().find(|group| group.id == id)?;
        self.go_on_without_the_group();
        Some(gone.name)
    }

    /// A group is always open while the board of one of its projects is shown.
    pub(crate) fn is_open(&self, group: &GroupSpace) -> bool {
        let is_shown = self.shown_group.is_none() && group.members.contains(&self.shown().project);
        is_shown || !group.is_folded
    }

    pub(crate) fn folded(&self, machine: MachineId) -> Vec<GroupId> {
        let groups = self.groups.iter().filter(|it| it.id.machine == machine);
        let folded = groups.filter(|group| group.is_folded);
        folded.map(|group| group.id.id.clone()).collect()
    }

    pub(crate) fn fold(&mut self, id: &MachineGroup, is_folded: bool) {
        if let Some(group) = self.group_mut(id) {
            group.is_folded = is_folded;
        }
    }

    fn all_rows(&self) -> Vec<EntryRow> {
        let mut rows = Vec::new();
        let mut entries = 0;
        for space in self.iter() {
            let project = &space.project;
            let group = self.group_of(project);
            // A group stands where its first project would.
            if group.is_some_and(|group| group.members[0] != *project) {
                continue;
            }
            entries += 1;
            rows.push(EntryRow {
                entry: match group {
                    Some(group) => Entry::Group(group.id.clone()),
                    None => Entry::Project(project.clone()),
                },
                number: number(entries, None),
                is_member: false,
            });
            let members = group.into_iter().flat_map(|group| &group.members);
            rows.extend((1..).zip(members).map(|(at, member)| EntryRow {
                entry: Entry::Project(member.clone()),
                number: number(entries, Some(at)),
                is_member: true,
            }));
        }
        rows
    }

    pub(crate) fn rows(&self) -> Vec<EntryRow> {
        let mut rows = self.all_rows();
        rows.retain(|row| match &row.entry {
            Entry::Project(project) => {
                { self.group_of(project) }.is_none_or(|group| self.is_open(group))
            }
            Entry::Group(_) => true,
        });
        rows
    }

    fn numbered(&self, number: u8) -> Option<Entry> {
        let mut rows = self.all_rows().into_iter();
        let found = rows.find(|row| row.number == Some(number))?;
        Some(found.entry)
    }

    pub(crate) fn counts_of(&self, entry: &Entry) -> Counts {
        let spaces = self.spaces_of(entry).into_iter();
        spaces.fold(Counts::default(), |sum, space| sum.plus(space.counts()))
    }
}

/// Both `entry` and `member` count from 1.
fn number(entry: u8, member: Option<u8>) -> Option<u8> {
    match member {
        _ if entry > 9 => None,
        None => Some(entry),
        Some(member) if member > 9 => None,
        Some(member) => Some(entry * 10 + member),
    }
}

impl App {
    pub(crate) fn board(&self) -> Board<Card> {
        self.spaces.board()
    }

    pub(crate) fn names(&self, space: &Space) -> Option<String> {
        self.spaces.shown_group().map(|_| space.label.clone())
    }

    pub(crate) fn board_name(&self) -> String {
        match self.spaces.shown_group() {
            Some(group) => group.name.to_string(),
            None => self.spaces.shown().label.clone(),
        }
    }

    pub(crate) fn current_card(&self) -> Option<Card> {
        let space = self.spaces.shown().number;
        self.current().map(|task| Card { space, task })
    }

    pub(crate) fn choose(&mut self, card: Card) {
        self.turn_to(card.space);
        self.spaces.select(card);
    }

    pub(crate) fn turn_to(&mut self, number: u64) {
        if self.spaces.shown().number != number {
            self.details = None;
            self.close_talk();
            self.spaces.turn_to(number);
        }
    }

    /// Whether something is open about this project, so that it has to stay the same.
    pub(crate) fn is_pinned(&self) -> bool {
        self.details.is_some() || self.talk.is_some() || self.form.is_some() || self.agree.is_some()
    }

    /// On the board of a group, the project is that of the chosen card, once nothing is open about
    /// another one.
    pub(crate) fn settle_the_project(&mut self) {
        if self.spaces.shown_group().is_none() {
            return;
        }
        let stays = self.closed.is_some() || self.is_pinned();
        if let Some(task) = self.spaces.sync_group(stays) {
            self.open_followed(task);
        }
        let closed = self.closed.as_ref().and_then(|closed| closed.selected);
        if let Some(card) = closed.filter(|_| !self.is_pinned()) {
            self.turn_to(card.space);
        }
    }

    /// Returns the name of the group whose board was shown, if the group is gone.
    pub(crate) fn fit_spaces(
        &mut self,
        machine: MachineId,
        projects: &[(Project, String)],
        groups: &[ProjectGroup],
    ) -> Option<GroupName> {
        if self.spaces.fit(machine, projects) {
            let started = self.form.as_ref().and_then(|form| form.group.started);
            self.leave_the_board();
            self.follow_started(started);
        }
        let gone = self.spaces.take_groups(machine, groups);
        let project = self.spaces.shown().project.clone();
        let entry = self.spaces.shown_entry();
        let on_the_board = self.spaces.on_the_board();
        if !on_the_board.iter().any(|space| space.project == project) {
            if self.is_pinned() {
                // What is open is about the card that was chosen on the board of the group.
                self.spaces.go_on_without_the_group();
            } else {
                self.spaces.show_entry(&entry);
            }
        }
        self.sync();
        if let Some(form) = &mut self.project_form {
            form.take_groups(&self.spaces);
        }
        // What was shown before is gone, so going back goes to what is shown now.
        let before = self.choosing.as_ref();
        if before.is_some_and(|before| !self.spaces.has(before)) {
            self.choosing = (!self.spaces.is_empty()).then(|| self.spaces.shown_entry());
        }
        self.fit_lead();
        gone
    }

    pub(crate) fn projects_told(&mut self, machine: MachineId, list: &ProjectList) {
        self.with_the_keys_kept(|app| app.take_projects(machine, list));
    }

    fn take_projects(&mut self, machine: MachineId, list: &ProjectList) {
        let (project, label) = {
            let shown = self.spaces.shown();
            (shown.project.clone(), shown.label.clone())
        };
        let had_projects = !self.spaces.is_empty();
        let listed = list.projects.iter();
        let projects: Vec<_> = { listed }
            .map(|it| (it.project.clone(), it.label.clone()))
            .collect();
        let gone = self.fit_spaces(machine, &projects, &list.groups);
        let form = self.project_form.as_ref();
        if form.is_some_and(|form| form.sending && form.change.machine() == machine) {
            // It can be what the user asked for, and the answer says so.
            return;
        }
        if had_projects && self.spaces.by_project(&project).is_none() {
            self.tell(Bottom::Message(say!(
                "{label} is not in nook anymore.",
                label
            )));
        } else if let Some(gone) = gone {
            let now = &self.spaces.shown().label;
            self.tell(Bottom::Message(say!(
                "The group “{gone}” is gone. This is the board of {now}.",
                gone,
                now
            )));
        }
    }

    /// On a project of a group, it folds that group and chooses it.
    pub(crate) fn fold_chosen(&mut self) {
        let entry = self.spaces.shown_entry();
        let (group, is_folded) = match &entry {
            Entry::Group(id) => (self.spaces.group(id), None),
            Entry::Project(project) => (self.spaces.group_of(project), Some(true)),
        };
        let Some(group) = group else {
            self.bottom = Bottom::Message(say!("Only a group can be folded.").to_owned());
            return;
        };
        let (id, is_folded) = (group.id.clone(), is_folded.unwrap_or(!group.is_folded));
        self.show_entry(&Entry::Group(id.clone()));
        self.spaces.fold(&id, is_folded);
    }

    pub(crate) fn switch_fold(&mut self, id: &MachineGroup) {
        let Some(group) = self.spaces.group(id) else {
            return;
        };
        let is_open = self.spaces.is_open(group);
        if is_open && self.spaces.shown_group().is_none() && self.is_member_shown(id) {
            // Its projects would stay in the list.
            self.show_entry(&Entry::Group(id.clone()));
        }
        self.spaces.fold(id, is_open);
    }

    fn is_member_shown(&self, id: &MachineGroup) -> bool {
        let group = self.spaces.group_of(&self.spaces.shown().project);
        group.is_some_and(|group| group.id == *id)
    }

    fn number_typed(&self, typed: Option<Digits>, digit: char, with_ctrl: bool) -> Digits {
        let mut typed = typed.unwrap_or_else(|| Digits {
            number: String::new(),
            with_ctrl,
            passes: false,
            at: self.clock,
        });
        typed.number.push(digit);
        typed
    }

    /// It does not wait: `1` shows the group 1, and a `1` after that its first project. A number
    /// that nothing has changes nothing.
    pub(crate) fn number_in_the_list(
        &mut self,
        typed: Option<Digits>,
        digit: char,
        with_ctrl: bool,
    ) {
        let mut typed = self.number_typed(typed, digit, with_ctrl);
        let number = &typed.number;
        // No number begins with a zero, so `01` is not `1`.
        let parsed = { number.parse().ok() }.filter(|_| !number.starts_with('0'));
        let Some(entry) = parsed.and_then(|it| self.spaces.numbered(it)) else {
            self.bottom = Bottom::Wrong(say!("Nothing has the number {number}.", number));
            self.digits = Some(typed);
            return;
        };
        typed.passes = self.choosing.is_none() && self.spaces.shown_entry() != entry;
        self.show_entry(&entry);
        if matches!(entry, Entry::Group(_)) {
            self.digits = Some(typed);
        }
    }

    /// Whether a further digit can still go on from the shown group to one of its projects.
    pub(crate) fn passes_the_board(&self) -> bool {
        let typed = self.digits.as_ref();
        typed.is_some_and(|typed| typed.passes && self.can_go_on(typed))
    }

    fn can_go_on(&self, typed: &Digits) -> bool {
        // If the clock was set back, a digit begins a new number.
        let ago = self.clock.duration_since(typed.at);
        ago.is_ok_and(|ago| ago < DIGITS_GO_ON)
    }

    /// It does not wait: `1` chooses task 1, and an `8` after that task 18. If no task has the
    /// number, the choice stays, so that `18` never ends on task 8.
    pub(crate) fn number_on_the_board(&mut self, typed: Option<Digits>, digit: char) {
        let typed = self.number_typed(typed, digit, false);
        let number = &typed.number;
        let space = self.spaces.shown();
        let has_number = |task: TaskId| task.to_string() == *number;
        let cards = self.board().in_list_order().into_iter();
        let begins: Vec<Card> = cards
            .filter(|card| card.space == space.number && card.task.to_string().starts_with(number))
            .collect();
        if let Some(&card) = begins.iter().find(|card| has_number(card.task)) {
            self.choose(card);
        } else if let Some(longer) = begins.first() {
            let more = say!(
                "No task {number} is here. Type on for {longer}.",
                number,
                longer = longer.task
            );
            self.bottom = Bottom::Message(more);
        } else {
            let is_closed =
                { space.live.tasks() }.any(|it| it.state.is_closed() && has_number(it.id));
            self.bottom = Bottom::Wrong(if is_closed {
                let lists = fill(
                    self.settings.keys(),
                    say!("<closed> lists the closed tasks."),
                );
                nook_words::sentences([say!("Task {number} is closed.", number), lists])
            } else if self.spaces.shown_group().is_some() {
                say!("{name} has no task {number}.", name = space.label, number)
            } else {
                say!("There is no task {number} on this board.", number)
            });
            self.digits = Some(typed);
            return;
        }
        let at = self.clock;
        self.digits = Some(Digits { at, ..typed });
    }

    /// Every key and every click takes the digits that were typed before it.
    pub(crate) fn take_digits(&mut self, with_ctrl: bool) -> Option<Digits> {
        let typed = self.digits.take();
        typed.filter(|typed| typed.with_ctrl == with_ctrl && self.can_go_on(typed))
    }
}

#[cfg(test)]
mod tests;
