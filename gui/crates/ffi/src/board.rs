use nook_app_model::card::{self, Mark};
use nook_app_model::clean::{one_line, sentence};
use nook_app_model::nook_protocol::board::Group;
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::task::{Task, TaskState};
use nook_app_model::{LeadKey, Link, ProjectView, Scope, Snapshot};
use nook_words::say;

use crate::base::BaseOffer;
use crate::computer::Computer;
use crate::shell::{TerminalOffer, says_open};

/// What a color means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Tone {
    Quiet,
    Waits,
    Stopped,
    Done,
    Works,
    Checks,
    Talks,
}

impl From<card::Tone> for Tone {
    fn from(tone: card::Tone) -> Self {
        match tone {
            card::Tone::Quiet => Self::Quiet,
            card::Tone::Waits => Self::Waits,
            card::Tone::Stopped => Self::Stopped,
            card::Tone::Done => Self::Done,
            card::Tone::Works => Self::Works,
            card::Tone::Checks => Self::Checks,
            card::Tone::Talks => Self::Talks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Place {
    /// Every project.
    All,
    Group {
        id: String,
    },
    Project {
        name: String,
    },
}

/// A row of the list of projects.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct PlaceView {
    pub place: Place,
    pub name: String,
    /// Such as that it is stopped, or that its terminal is open.
    pub about: Option<String>,
    /// It belongs to the group above it.
    pub is_under: bool,
    pub needs_you: u32,
    /// Something runs there.
    pub works: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StageView {
    pub name: String,
    pub symbol: String,
    pub turns: bool,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CardView {
    pub project: String,
    pub number: u64,
    /// Only if the place shows several projects.
    pub project_name: Option<String>,
    pub title: String,
    pub symbol: String,
    pub turns: bool,
    pub tone: Tone,
    pub reason: String,
    /// How many other reasons there are.
    pub others: u32,
    pub stages: Vec<StageView>,
    pub age: String,
    pub needs_you: bool,
    pub issue: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct ColumnView {
    pub name: String,
    pub tone: Tone,
    pub cards: Vec<CardView>,
    /// To show if there are none.
    pub nothing: String,
    /// How many agents may work at once.
    pub slots: Option<u32>,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct BoardView {
    /// Of the place. It can be another one than was asked for, if that is gone.
    pub place: Place,
    pub name: String,
    pub places: Vec<PlaceView>,
    pub columns: Vec<ColumnView>,
    /// The column to begin with on a phone.
    pub first_column: u32,
    pub needs_you: u32,
    pub closed: u32,
    /// Above them, with whose they are.
    pub closed_title: String,
    /// Before the first answer, nothing is known of the computer.
    pub is_connecting: bool,
    /// If not, this is what was known last.
    pub is_online: bool,
    /// What a person should know first, such as that there is no connection.
    pub notice: Option<String>,
    /// The button for a conversation with the lead, if the place has one.
    pub lead: Option<String>,
    /// For the terminal in the clone, if the place is one project.
    pub terminal: Option<TerminalOffer>,
    /// For the base branch of the project.
    pub base: Option<BaseOffer>,
    /// The button that takes over the settings of the computer, if its app tells them.
    pub take_over: Option<String>,
}

#[uniffi::export]
impl Computer {
    pub fn board(&self, place: Place) -> BoardView {
        let snapshot = self.snapshot();
        let (place, scope, name) = find(&snapshot, place);
        let board = snapshot.board(&scope);
        let has_several = !matches!(scope, Scope::Project(_));
        let project = match &scope {
            Scope::Project(name) => snapshot.project(name),
            Scope::Group(_) | Scope::All => None,
        };
        let columns = Group::COLUMNS.map(|group| {
            let (tone, nothing) = of_column(group);
            let cards = board.column(group).iter().filter_map(|&spot| {
                let (project, task) = snapshot.at(spot)?;
                Some(self.card(project, task, has_several))
            });
            let slots = project.filter(|_| group == Group::Working);
            let slots = slots.and_then(ProjectView::slots);
            ColumnView {
                name: group.title().to_owned(),
                tone,
                cards: cards.collect(),
                nothing: nothing.to_owned(),
                slots: slots.and_then(|slots| Some(count(slots.max_parallel?.get()))),
            }
        });
        // What waits comes first, and then what happens.
        let order = [2, 1, 0, 3];
        let first = order.into_iter().find(|&at| !columns[at].cards.is_empty());
        let notice = snapshot.link.says().or_else(|| {
            let project = project?;
            let refused = project.refused.as_deref().map(sentence);
            refused.or_else(|| Some(sentence(&one_line(&project.stop()?.to_string())) + "."))
        });
        let lead = (place != Place::All).then(|| say!("Lead of {name}", name));
        BoardView {
            place,
            name,
            places: places(&snapshot),
            first_column: first.map_or(2, |at| u32::try_from(at).unwrap_or(2)),
            columns: columns.into(),
            needs_you: count(snapshot.needs_you()),
            closed: count(board.closed),
            closed_title: snapshot.closed_title(&scope),
            is_connecting: snapshot.link == Link::Connecting,
            is_online: snapshot.link.is_online(),
            notice,
            lead,
            terminal: project.and_then(TerminalOffer::of_project),
            base: project.and_then(ProjectView::base).map(BaseOffer::from),
            take_over: self.take_over().filter(|_| snapshot.link.is_online()),
        }
    }

    /// The tasks that are merged, dropped, or cleaned, the newest first.
    pub fn closed(&self, place: Place) -> Vec<CardView> {
        let snapshot = self.snapshot();
        let (_, scope, _) = find(&snapshot, place);
        let projects = snapshot.projects.iter().filter(|project| match &scope {
            Scope::Project(name) => project.key.project == *name,
            Scope::Group(group) => project.group.as_ref() == Some(group),
            Scope::All => true,
        });
        let has_several = !matches!(scope, Scope::Project(_));
        let tasks = projects.flat_map(|project| project.tasks().map(move |task| (project, task)));
        let mut closed: Vec<_> = tasks.filter(|(_, task)| task.group().is_none()).collect();
        closed.sort_by_key(|(_, task)| std::cmp::Reverse(task.state_since));
        let cards = closed.into_iter();
        cards
            .map(|(project, task)| self.card(project, task, has_several))
            .collect()
    }
}

impl Computer {
    /// `None` for all projects, and for one that is gone.
    pub(crate) fn lead_of(&self, place: Place) -> Option<LeadKey> {
        let of = match find(&self.snapshot(), place).1 {
            Scope::Project(name) => LeadOf::Project(name),
            Scope::Group(id) => LeadOf::Group(id),
            Scope::All => return None,
        };
        let machine = self.machine.id();
        Some(LeadKey { machine, of })
    }

    pub(crate) fn card(&self, project: &ProjectView, task: &Task, has_several: bool) -> CardView {
        let card = self.now(|now| card::Card::of(task, now));
        let (reason, others) = match task.state {
            TaskState::NeedsReview => split_others(&card.reason),
            _ => (card.reason.as_str(), 0),
        };
        CardView {
            project: project.key.project.to_string(),
            number: task.id.get(),
            project_name: has_several.then(|| project.label.clone()),
            title: card.title,
            symbol: card.mark.symbol().to_owned(),
            turns: card.mark == Mark::Turns,
            tone: card.tone.into(),
            reason: reason.to_owned(),
            others,
            stages: stages(task),
            age: card.age,
            needs_you: card.needs_you,
            issue: card.issue,
        }
    }
}

/// Its place among the stages of a task.
const PULL_REQUEST: usize = 3;

fn stages(task: &Task) -> Vec<StageView> {
    let number = task.pull_request.as_ref().map(|open| open.number);
    let stages = { card::stages(task).into_iter().enumerate() }.map(|(at, stage)| StageView {
        name: match number {
            Some(number) if at == PULL_REQUEST => say!("PR #{number}", number),
            _ => stage.name.to_owned(),
        },
        symbol: stage.mark.symbol().to_owned(),
        turns: stage.mark == Mark::Turns,
        tone: stage.tone.into(),
    });
    stages.collect()
}

pub(crate) fn count(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The number at the end of `Out of scope: a.rs +2`, which has to be seen also if there is no room
/// for all of the reason.
pub(crate) fn split_others(reason: &str) -> (&str, u32) {
    let split = reason.rsplit_once(" +");
    let split = split.and_then(|(first, others)| Some((first, others.parse().ok()?)));
    split.unwrap_or((reason, 0))
}

fn of_column(group: Group) -> (Tone, &'static str) {
    match group {
        Group::Queued => (Tone::Quiet, say!("Nothing waits for a slot.")),
        Group::Working => (Tone::Works, say!("No agent is working.")),
        Group::NeedsYou => (Tone::Waits, say!("Nothing needs you.")),
        Group::Ready => (Tone::Done, say!("Nothing is ready yet.")),
    }
}

fn find(snapshot: &Snapshot, place: Place) -> (Place, Scope, String) {
    match &place {
        Place::All => {}
        Place::Group { id } => {
            let mut groups = snapshot.groups.iter();
            if let Some(group) = groups.find(|group| group.id.to_string() == *id) {
                let name = one_line(&group.name.to_string());
                return (place, Scope::Group(group.id.clone()), name);
            }
        }
        Place::Project { name } => {
            let mut projects = snapshot.projects.iter();
            if let Some(project) = projects.find(|it| it.key.project.as_str() == name) {
                let scope = Scope::Project(project.key.project.clone());
                return (place, scope, project.label.clone());
            }
        }
    }
    (Place::All, Scope::All, all_places())
}

fn all_places() -> String {
    say!("Needs you").to_owned()
}

fn places(snapshot: &Snapshot) -> Vec<PlaceView> {
    let works = |project: &ProjectView| project.tasks().any(|task| task.state.is_active());
    let of_project = |project: &ProjectView, is_under| {
        let stopped = project.stop().map(|_| say!("Stopped").to_owned());
        let terminal = project.has_terminal().then(says_open);
        let about: Vec<_> = stopped.into_iter().chain(terminal).collect();
        let about = (!about.is_empty()).then(|| about.join(" · "));
        let refused = project
            .refused
            .as_ref()
            .map(|_| say!("Not readable").to_owned());
        PlaceView {
            place: Place::Project {
                name: project.key.project.to_string(),
            },
            name: project.label.clone(),
            about: refused.or(about),
            is_under,
            needs_you: count(project.needs_you()),
            works: works(project),
        }
    };
    let mut places = vec![PlaceView {
        place: Place::All,
        name: all_places(),
        about: None,
        is_under: false,
        needs_you: count(snapshot.needs_you()),
        works: false,
    }];
    for group in &snapshot.groups {
        let projects = || {
            let all = snapshot.projects.iter();
            all.filter(|project| project.group.as_ref() == Some(&group.id))
        };
        places.push(PlaceView {
            place: Place::Group {
                id: group.id.to_string(),
            },
            name: one_line(&group.name.to_string()),
            about: None,
            is_under: false,
            needs_you: count(projects().map(ProjectView::needs_you).sum()),
            works: projects().any(works),
        });
        places.extend(projects().map(|project| of_project(project, true)));
    }
    let alone = snapshot.projects.iter().filter(|it| it.group.is_none());
    places.extend(alone.map(|project| of_project(project, false)));
    places
}

#[cfg(test)]
mod tests {
    use super::split_others;

    #[test]
    fn the_number_of_other_reasons_is_told_from_the_reason() {
        for (reason, expected) in [
            ("Out of scope: a.rs +2", ("Out of scope: a.rs", 2)),
            ("Out of scope: a.rs", ("Out of scope: a.rs", 0)),
            ("note: 1 + 1", ("note: 1 + 1", 0)),
            ("C +x", ("C +x", 0)),
        ] {
            assert_eq!(split_others(reason), expected);
        }
    }
}
