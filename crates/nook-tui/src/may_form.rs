//! The rows in the dialog of a project or a group that say what its lead may do without being asked.

use std::iter;

use nook_client::text::one_line;
use nook_core::project::lead_may::{FromIssues, LeadMay};
use nook_core::protocol::{LeadKey, Request, Response};
use ratatui::layout::Rect;

use crate::app::App;
use crate::asker::{Ask, Got, Then, Work};
use crate::canvas::Canvas;
use crate::form::sentence;
use crate::project_form::ProjectForm;
use crate::theme::{Hue, Theme};
use crate::ui::Does;

/// What is above the rows, and what is below them.
pub(crate) const TITLE: &str = "the lead may, without being asked";
pub(crate) const NEVER: &str = "never merges, approves, or drops";

/// Where the values begin.
pub(crate) const VALUE_AT: u16 = 14;

/// One of the two rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Issues,
    NeedsYou,
}

impl Part {
    const ISSUES: [(FromIssues, &'static str); 3] = [
        (FromIssues::Off, "off"),
        (FromIssues::Suggest, "suggest tasks"),
        (FromIssues::Add, "add tasks"),
    ];
    const NEEDS_YOU: [(bool, &'static str); 2] = [(false, "off"), (true, "deal with small things")];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Issues => "issues",
            Self::NeedsYou => "needs you",
        }
    }

    /// What can be chosen, and the place of what `may` says.
    fn choices(self, may: LeadMay) -> (Vec<&'static str>, usize) {
        let (names, at): (Vec<_>, _) = match self {
            Self::Issues => (
                Self::ISSUES.iter().map(|it| it.1).collect(),
                Self::ISSUES.iter().position(|it| it.0 == may.issues),
            ),
            Self::NeedsYou => (
                Self::NEEDS_YOU.iter().map(|it| it.1).collect(),
                Self::NEEDS_YOU
                    .iter()
                    .position(|it| it.0 == may.small_things),
            ),
        };
        (names, at.unwrap_or(0))
    }
}

/// What a person changed. What they left alone is not in it, because somebody else can have changed
/// that meanwhile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MayChange {
    pub(crate) issues: Option<FromIssues>,
    pub(crate) small_things: Option<bool>,
}

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct MayRows {
    /// What the daemon said, once it has.
    saved: Option<LeadMay>,
    /// Whether the daemon could not say it. Nothing can be chosen then.
    is_unknown: bool,
    /// Whether it was sent and something went wrong. A part can be saved then, and not as `saved` says.
    may_be_saved: bool,
    chosen: MayChange,
    /// The row that has the keys.
    pub(crate) at: Option<Part>,
}

impl MayRows {
    /// What the rows show, if the daemon has said what is saved.
    fn now(&self) -> Option<LeadMay> {
        self.saved.map(|saved| LeadMay {
            issues: self.chosen.issues.unwrap_or(saved.issues),
            small_things: self.chosen.small_things.unwrap_or(saved.small_things),
        })
    }

    pub(crate) fn can_choose(&self) -> bool {
        self.saved.is_some()
    }

    /// What is to be saved, or `None` if all of it is as it was.
    pub(crate) fn change(&self) -> Option<MayChange> {
        let saved = self.saved?;
        let sends_all = self.may_be_saved;
        let chosen = self.chosen;
        let change = MayChange {
            issues: { chosen.issues }.filter(|it| sends_all || *it != saved.issues),
            small_things: { chosen.small_things }
                .filter(|it| sends_all || *it != saved.small_things),
        };
        (change != MayChange::default()).then_some(change)
    }

    /// Takes in that it was sent and that something went wrong, perhaps only after it was saved.
    pub(crate) fn was_refused(&mut self) {
        self.may_be_saved = true;
    }

    /// Chooses what is at the place `at` of the row `part`, or its last one.
    pub(crate) fn choose(&mut self, part: Part, at: usize) {
        if !self.can_choose() {
            return;
        }
        match part {
            Part::Issues => {
                let at = at.min(Part::ISSUES.len() - 1);
                self.chosen.issues = Some(Part::ISSUES[at].0);
            }
            Part::NeedsYou => {
                let at = at.min(Part::NEEDS_YOU.len() - 1);
                self.chosen.small_things = Some(Part::NEEDS_YOU[at].0);
            }
        }
    }

    /// Moves the choice in the row that has the keys. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        if let (Some(part), Some(now)) = (self.at, self.now()) {
            let at = part.choices(now).1.saturating_add_signed(steps);
            self.choose(part, at);
        }
    }

    /// Draws the values of `part` in `area`, and what is chosen between two marks.
    pub(crate) fn draw(
        &self,
        part: Part,
        (canvas, theme): (&mut Canvas<'_>, Theme),
        area: Rect,
        hits: &mut Vec<(Rect, Does)>,
    ) {
        let dim = theme.fg(Hue::Dim);
        let Some(now) = self.now() else {
            let says = if self.is_unknown {
                "not known now"
            } else {
                "…"
            };
            canvas.put(area.x, area.y, says, dim);
            return;
        };
        let (names, chosen) = part.choices(now);
        let mut x = area.x;
        for (at, name) in names.into_iter().enumerate() {
            let (text, style) = match (at == chosen, self.at == Some(part)) {
                (true, true) => (format!("‹ {name} ›"), theme.bold(Hue::Blue)),
                (true, false) => (format!("‹ {name} ›"), theme.fg(Hue::Text)),
                (false, _) => (name.to_owned(), dim),
            };
            let width = u16::try_from(text.chars().count()).unwrap_or(u16::MAX);
            canvas.put(x, area.y, &text, style);
            let place = Rect { x, width, ..area };
            let place = place.intersection(area);
            if !place.is_empty() {
                hits.push((place, Does::LeadMay(part, at)));
            }
            x = x.saturating_add(width + if at == chosen { 2 } else { 3 });
        }
    }
}

/// `work`, and before it what the lead may do, or whichever of the two there is.
pub(crate) fn with_may(lead: LeadKey, may: Option<MayChange>, work: Option<Work>) -> Option<Work> {
    let Some(may) = may else {
        return work;
    };
    let then = work.map(Box::new);
    Some(Work::LetLead { lead, may, then })
}

/// What `whose` lead does without being asked, now that this was changed to `may`.
pub(crate) fn does_now(whose: &str, may: LeadMay) -> String {
    let does = may.does();
    if does.is_empty() {
        return format!("{whose} does nothing without being asked now.");
    }
    format!("{whose} {} now.", does.join(" and "))
}

/// What has the keys in the dialog of a project or a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Name,
    Group,
    May(Part),
}

impl ProjectForm {
    /// What can have the keys, from top to bottom.
    fn all_with_keys(&self) -> Vec<Focus> {
        let group = self.group.iter().map(|_| Focus::Group);
        let may = self.may.iter().filter(|may| may.can_choose());
        let may = may.flat_map(|_| [Part::Issues, Part::NeedsYou].map(Focus::May));
        iter::once(Focus::Name).chain(group).chain(may).collect()
    }

    pub(crate) fn focus(&self) -> Focus {
        let may = self.may.as_ref().and_then(|may| may.at);
        match (may, &self.group) {
            (Some(part), _) => Focus::May(part),
            (None, Some(group)) if group.has_keys => Focus::Group,
            _ => Focus::Name,
        }
    }

    /// Gives `focus` the keys, if it can have them.
    pub(crate) fn go(&mut self, focus: Focus) {
        if !self.all_with_keys().contains(&focus) {
            return;
        }
        if let Some(group) = &mut self.group {
            group.has_keys = focus == Focus::Group;
        }
        if let Some(may) = &mut self.may {
            may.at = match focus {
                Focus::May(part) => Some(part),
                Focus::Name | Focus::Group => None,
            };
        }
    }

    /// What gets the keys next, or what had them before. After the last one comes the first.
    pub(crate) fn beside(&self, is_next: bool) -> Focus {
        let all = self.all_with_keys();
        let at = all.iter().position(|it| *it == self.focus()).unwrap_or(0);
        let steps = if is_next { 1 } else { all.len() - 1 };
        all[(at + steps) % all.len()]
    }

    /// Moves the choice in the row about the lead that has the keys.
    pub(crate) fn step_may(&mut self, steps: isize) {
        if let Some(may) = &mut self.may {
            may.step(steps);
        }
    }
}

impl App {
    /// Asks what `lead` may do, for the dialog `form`.
    pub(crate) fn ask_what_the_lead_may(&mut self, form: u64, lead: LeadKey) {
        let request = Request::LetLead {
            lead,
            issues: None,
            small_things: None,
        };
        self.asks.push(Ask::daemon(request, Then::LeadMay { form }));
    }

    /// Takes in what the daemon said about that, if the dialog is still open.
    pub(crate) fn lead_may_answered(&mut self, form: u64, got: Result<Got, String>) {
        let open = self.project_form.as_mut();
        let Some(open) = open.filter(|open| open.number == form) else {
            return;
        };
        let Some(may) = &mut open.may else {
            return;
        };
        let why = match got {
            Ok(Got::Response(Response::LeadMay(saved))) => {
                may.saved = Some(saved);
                return;
            }
            Ok(other) => other.unexpected(),
            Err(why) => why,
        };
        may.is_unknown = true;
        let why = one_line(&why);
        let says = format!("Nook cannot say what the lead may do: {why}");
        // What the person was refused matters more.
        open.error.get_or_insert(sentence(&says));
    }

    /// A click on what a lead may do chooses it.
    pub(crate) fn choose_lead_may(&mut self, part: Part, at: usize) {
        let form = self.project_form.as_mut().filter(|form| !form.sending);
        if let Some(form) = form {
            form.go(Focus::May(part));
            if let Some(may) = &mut form.may {
                may.choose(part, at);
            }
        }
    }
}

#[cfg(test)]
mod tests;
