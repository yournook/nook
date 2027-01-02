//! Goes from one board to another: by the numbers of the places, and with the keys in the sidebar.

use std::time::Duration;

use gpui::{Context, FocusHandle, Modifiers, Task, Window};
use nook_app_model::nook_protocol::project::group::GroupId;
use nook_app_model::places::Digits;
use nook_app_model::{Scope, Snapshot};

use super::Shell;
use crate::nook::Nook;

/// Longer than somebody holds cmd for another key, such as in cmd+c.
const HELD: Duration = Duration::from_millis(400);

pub struct Places {
    /// Where the keys go while they choose a place in the sidebar.
    pub(crate) keys: FocusHandle,
    /// The place from before they went there, as long as they are there.
    before: Option<Scope>,
    digits: Digits,
    /// The [`Typed::touches`](super::typed::Typed::touches) at the last digit.
    digit_at: u64,
    numbers: Numbers,
}

/// Beside the places.
enum Numbers {
    Hidden,
    /// cmd or ctrl has just gone down.
    Soon(#[expect(dead_code, reason = "ends with it")] Task<()>),
    Shown,
}

/// A row of the sidebar.
pub(crate) struct Listed {
    pub scope: Scope,
    pub number: Option<u8>,
    pub is_member: bool,
}

impl Places {
    pub(super) fn new(keys: FocusHandle) -> Self {
        Self {
            keys,
            before: None,
            digits: Digits::default(),
            digit_at: 0,
            numbers: Numbers::Hidden,
        }
    }

    pub(super) fn leave(&mut self) {
        self.before = None;
    }
}

impl Shell {
    /// The places as the sidebar has them.
    pub(crate) fn listed(&self, snapshot: &Snapshot) -> Vec<Listed> {
        let all = Listed {
            scope: Scope::All,
            number: Some(0),
            is_member: false,
        };
        let mut is_hidden = false;
        let places = snapshot.places().into_iter().filter_map(|row| {
            let listed = Listed {
                scope: row.place.into(),
                number: row.number,
                is_member: row.is_member,
            };
            if !listed.is_member {
                is_hidden =
                    matches!(&listed.scope, Scope::Group(id) if self.is_folded(id, snapshot));
            }
            (!listed.is_member || !is_hidden).then_some(listed)
        });
        std::iter::once(all).chain(places).collect()
    }

    fn is_member_shown(&self, group: &GroupId, snapshot: &Snapshot) -> bool {
        let Scope::Project(name) = &self.scope else {
            return false;
        };
        { snapshot.project(name) }.is_some_and(|project| project.group.as_ref() == Some(group))
    }

    /// A group is always open while the board of one of its projects is shown.
    pub(crate) fn is_folded(&self, group: &GroupId, snapshot: &Snapshot) -> bool {
        self.folded.contains(group) && !self.is_member_shown(group, snapshot)
    }

    pub(crate) fn fold(&mut self, group: &GroupId, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        if self.is_folded(group, &snapshot) {
            self.folded.remove(group);
        } else {
            self.folded.insert(group.clone());
            if self.is_member_shown(group, &snapshot) {
                // Its projects would stay in the list.
                self.turn_to(Scope::Group(group.clone()), window, cx);
            }
        }
        cx.notify();
    }

    /// Whether the keys choose a place in the sidebar.
    pub(crate) fn is_choosing_place(&self) -> bool {
        self.places.before.is_some()
    }

    /// Shows this board. The keys go there too, unless they are in the sidebar.
    fn turn_to(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_choosing_place() {
            return self.go_to(scope, window, cx);
        }
        self.show_board(scope, cx);
        let snapshot = Nook::read(cx).snapshot().clone();
        let listed = self.listed(&snapshot);
        let at = listed.iter().position(|row| row.scope == self.scope);
        // What needs the person everywhere stands above what scrolls.
        if let Some(at) = at.and_then(|at| at.checked_sub(1)) {
            self.side_scroll.scroll_to_item(at);
        }
    }

    pub(super) fn next_place(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let mut all = self.listed(&snapshot);
        let at = all.iter().position(|row| row.scope == self.scope);
        let length = all.len().cast_signed();
        let next = at.unwrap_or(0).cast_signed().saturating_add(by);
        let next = all.swap_remove(next.rem_euclid(length).cast_unsigned());
        self.turn_to(next.scope, window, cx);
    }

    pub(crate) fn end_place(&mut self, is_last: bool, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let mut all = self.listed(&snapshot);
        let at = if is_last { all.len() - 1 } else { 0 };
        self.turn_to(all.swap_remove(at).scope, window, cx);
    }

    pub(super) fn go_to_number(
        &mut self,
        digit: char,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let touches = self.typed.touches();
        if touches != self.places.digit_at + 1 {
            self.places.digits.forget();
        }
        self.places.digit_at = touches;
        let now = cx.background_executor().now();
        let snapshot = Nook::read(cx).snapshot().clone();
        match self.places.digits.press(digit, now, &snapshot) {
            Ok(scope) => self.turn_to(scope, window, cx),
            Err(says) => self.say(says.into(), true, cx),
        }
    }

    /// Gives the keys to the sidebar, or goes back to the place from before.
    pub(super) fn switch_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_choosing_place() {
            return self.leave_places(window, cx);
        }
        self.hides_sidebar = false;
        self.focus_on_board(self.places.keys.clone(), window, cx);
        self.places.before = Some(self.scope.clone());
    }

    pub(super) fn leave_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let before = self.places.before.take();
        let before = before.filter(|scope| self.is_there(scope, &snapshot));
        self.go_to(before.unwrap_or_else(|| self.scope.clone()), window, cx);
    }

    pub(crate) fn has_numbers(&self) -> bool {
        matches!(self.places.numbers, Numbers::Shown)
    }

    /// The numbers are there once somebody holds cmd or ctrl, alone, where a digit would go to them.
    pub(super) fn heed_modifiers(&mut self, held: Modifiers, cx: &mut Context<Self>) {
        let alone = [Modifiers::command(), Modifiers::control()].contains(&held);
        if !alone || !self.is_board_in_front() {
            return self.hide_numbers(cx);
        }
        if matches!(self.places.numbers, Numbers::Hidden) {
            self.places.numbers = Numbers::Soon(cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(HELD).await;
                let _ = shell.update(cx, |shell, cx| {
                    shell.places.numbers = Numbers::Shown;
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn hide_numbers(&mut self, cx: &mut Context<Self>) {
        self.places.numbers = Numbers::Hidden;
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
