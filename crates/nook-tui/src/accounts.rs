//! The accounts in the dialog of the usage.
//!
//! The daemon keeps them, and its next message shows what became of a request.

use std::time::Duration;

use nook_protocol::account::{AccountKey, AccountList, AccountName, AccountReport, Override};
use nook_protocol::config::Kind;
use nook_protocol::protocol::Request;
use nook_protocol::usage::{Finding, Usage};
use nook_words::{said_by_daemon, say};

use crate::app::{App, Bottom};
use crate::asker::{Ask, Then};
use crate::field::{Field, Typed};
use crate::input::letter_hint;
use crate::machine::MachineId;
use crate::parts::{Button, Look};
use crate::text::wrap_between_words;
use crate::theme::Hue;
use crate::ui::{Area, Ui};
use crate::usage::usage_of;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;

const ROWS: usize = 3;

/// Of all sentences together about why the choice has no effect. If the accounts need the room,
/// there are fewer, but never less than `LEAST_DOUBT_ROWS`.
const DOUBT_ROWS: usize = 6;
const LEAST_DOUBT_ROWS: usize = 2;

/// For how long the numbers of the accounts that new agents do not use are recent enough. To ask
/// again starts their agents.
const RECENT: Duration = Duration::from_mins(5);

/// For an agent that [cannot sign out](signs_out).
fn only_deletes() -> &'static str {
    say!(
        "nook deletes its logins and conversations, but cannot sign out, so the logins may stay valid at the providers."
    )
}

fn signs_out(kind: Kind) -> bool {
    kind.login().is_none_or(|login| login.sign_out.is_some())
}

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct AccountsDialog {
    at: Option<Choice>,
    pub(crate) question: Option<Question>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Account(AccountKey),
    Add(Kind),
}

impl Choice {
    pub(crate) fn kind(self) -> Kind {
        match self {
            Self::Account(key) => key.kind,
            Self::Add(kind) => kind,
        }
    }
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Question {
    Add(Kind, Field),
    Rename(AccountKey, Field),
    Remove(AccountKey),
}

impl App {
    /// That of the open dialog, or else that of the shown project.
    pub(crate) fn usage_on(&self) -> MachineId {
        { self.shows_usage }.unwrap_or(self.spaces.shown().project.machine)
    }

    pub(crate) fn accounts(&self) -> &AccountList {
        &self.machines[self.usage_on()].accounts
    }

    pub(crate) fn usages(&self) -> Option<&Vec<Usage>> {
        self.machines[self.usage_on()].usage.as_ref()
    }

    /// What decides in place of the choice about the login of a new agent of `kind` in the shown
    /// project.
    pub(crate) fn decider(&self, kind: Kind) -> Option<&Override> {
        let shown = &self.spaces.shown().label;
        let mut overrides = self.accounts().overrides.iter();
        overrides.find(|it| {
            let projects = it.projects.as_ref();
            it.kind == kind && projects.is_none_or(|projects| projects.contains(shown))
        })
    }

    pub(crate) fn account_of_new(&self, kind: Kind) -> AccountKey {
        match self.decider(kind) {
            Some(_) => kind.into(),
            None => self.accounts().chosen(kind),
        }
    }

    /// The accounts that new agents do not use are asked only now. The daemon also looks again for
    /// what decides in place of a choice, and for the kinds that cannot tell their usage.
    pub(crate) fn open_usage(&mut self) {
        self.shows_usage = Some(self.spaces.shown().project.machine);
        self.account_dialog = AccountsDialog::default();
        let is_old = |usage: &Usage| {
            let ago = { usage.answer.as_ref() }.map(|it| self.clock.duration_since(it.at));
            let is_recent = ago.is_some_and(|ago| ago.is_ok_and(|ago| ago < RECENT));
            self.accounts().chosen(usage.kind) != usage.key() && !is_recent
        };
        let request = if self.usages().into_iter().flatten().any(is_old) {
            Request::RefreshUsage
        } else {
            Request::ListAccounts
        };
        self.asks_about_accounts(request);
    }

    pub(crate) fn shows_accounts_of(&self, kind: Kind) -> bool {
        let mut usages = self.usages().into_iter().flatten();
        usages.any(|usage| usage.kind == kind && usage.is_used())
            || self.accounts().without_usage.contains(&kind)
            || self.accounts().of(kind).nth(1).is_some()
    }

    pub(crate) fn account_choices(&self) -> Vec<Choice> {
        let kinds = Kind::all().filter(|kind| self.shows_accounts_of(*kind));
        let of = |kind| {
            let accounts = self.accounts().of(kind).map(|it| Choice::Account(it.key));
            let adds = self.accounts().of(kind).next().map(|_| Choice::Add(kind));
            accounts.chain(adds)
        };
        kinds.flat_map(of).collect()
    }

    pub(crate) fn account_choice(&self) -> Option<Choice> {
        let all = self.account_choices();
        let at = self.account_dialog.at.filter(|at| all.contains(at));
        let used = |first: &Choice| Choice::Account(self.accounts().chosen(first.kind()));
        at.or_else(|| all.first().map(used))
    }

    pub(crate) fn choose_account(&mut self, key: AccountKey) {
        self.account_dialog.at = Some(Choice::Account(key));
    }

    pub(crate) fn step_account(&mut self, steps: isize) {
        let all = self.account_choices();
        let at = all.iter().position(|it| Some(*it) == self.account_choice());
        let to = at.unwrap_or(0).saturating_add_signed(steps);
        if let Some(last) = all.len().checked_sub(1) {
            self.account_dialog.at = Some(all[to.min(last)]);
        }
    }

    /// A second click does the same as `enter`.
    pub(crate) fn pick_account(&mut self, at: usize) {
        let Some(&picked) = self.account_choices().get(at) else {
            return;
        };
        if self.account_dialog.question.is_some() {
            return;
        }
        if self.account_choice() == Some(picked) {
            self.use_choice(picked);
        } else {
            self.account_dialog.at = Some(picked);
        }
    }

    fn use_choice(&mut self, choice: Choice) {
        match choice {
            Choice::Add(kind) => {
                self.account_dialog.question = Some(Question::Add(kind, Field::line()));
            }
            Choice::Account(key) if self.accounts().chosen(key.kind) == key => {}
            Choice::Account(key) => {
                if self.is_usable(key) {
                    self.asks_about_accounts(Request::UseAccount(key));
                }
            }
        }
    }

    /// If the account is not complete, the user is told what can be done with it.
    fn is_usable(&mut self, key: AccountKey) -> bool {
        let account = self.accounts().find(key);
        let left = account
            .filter(|account| account.is_left_over)
            .map(about_left);
        let is_usable = left.is_none();
        if let Some(why) = left {
            self.bottom = Bottom::Wrong(why);
        }
        is_usable
    }

    fn asks_about_accounts(&mut self, request: Request) {
        let machine = self.usage_on();
        self.asks.push(Ask::daemon(machine, request, Then::Tried));
    }

    pub(crate) fn account_key(&mut self, key: KeyEvent) {
        if let Some(question) = self.account_dialog.question.take() {
            self.account_dialog.question = self.answer_question(question, key);
            return;
        }
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        let choice = self.account_choice();
        match (key.code, choice) {
            (KeyCode::Char('j') | KeyCode::Down, _) => self.step_account(1),
            (KeyCode::Char('k') | KeyCode::Up, _) => self.step_account(-1),
            (KeyCode::Enter, Some(choice)) => self.use_choice(choice),
            (KeyCode::Char('e'), Some(Choice::Account(key))) => {
                if let Some(account) = self.own_account(
                    key,
                    say!("default is your login without nook, so it cannot be renamed."),
                ) && self.is_usable(key)
                {
                    let field = Field::line().with(&account.name);
                    self.account_dialog.question = Some(Question::Rename(key, field));
                }
            }
            (KeyCode::Char('D'), Some(Choice::Account(key))) => {
                let Some(account) = self.own_account(
                    key,
                    say!("default is your login without nook, so it cannot be removed."),
                ) else {
                    return;
                };
                if account.running > 0 {
                    self.bottom = Bottom::Wrong(say!(
                        "{name} is used by a running agent. It can be removed after that has ended.",
                        name = account.name
                    ));
                } else {
                    self.account_dialog.question = Some(Question::Remove(key));
                }
            }
            (KeyCode::Char(char), _) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(letter_hint().to_owned());
            }
            _ => {}
        }
    }

    /// `None` after saying `why` nook cannot change the login that it did not make.
    fn own_account(&mut self, key: AccountKey, why: &str) -> Option<AccountReport> {
        let account = self.accounts().find(key).cloned();
        if key.id.is_none() {
            self.bottom = Bottom::Wrong(why.to_owned());
            return None;
        }
        account
    }

    fn answer_question(&mut self, mut question: Question, key: KeyEvent) -> Option<Question> {
        let typed = match (&mut question, key.code) {
            (Question::Add(_, field) | Question::Rename(_, field), _) => field.key(key),
            (Question::Remove(_), KeyCode::Enter) => Typed::Send,
            (Question::Remove(_), KeyCode::Esc | KeyCode::Char('q')) => Typed::Close,
            (Question::Remove(_), _) => Typed::Editing,
        };
        match typed {
            Typed::Editing => return Some(question),
            Typed::Close => return None,
            Typed::Send => {}
        }
        let (kind, own, text) = match &question {
            Question::Remove(key) => {
                let account = *key;
                let without_sign_out = false;
                self.asks_about_accounts(Request::RemoveAccount {
                    account,
                    without_sign_out,
                });
                return None;
            }
            Question::Add(kind, field) => (*kind, None, field.text()),
            Question::Rename(key, field) => (key.kind, Some(*key), field.text()),
        };
        let name = match text.parse::<AccountName>() {
            Ok(name) => name,
            Err(why) => {
                self.bottom = Bottom::Wrong(why);
                return Some(question);
            }
        };
        let is_taken = |it: &AccountReport| Some(it.key) != own && it.name == name.as_str();
        if self.accounts().of(kind).any(is_taken) {
            let (name, title) = (name.as_str(), kind.title());
            let why = say!(
                "There is an account {name} of {title} already.",
                name,
                title
            );
            self.bottom = Bottom::Wrong(why);
            return Some(question);
        }
        match own {
            Some(account) => self.asks_about_accounts(Request::RenameAccount { account, name }),
            None => self.begin_sign_in(kind, name),
        }
        None
    }

    pub(crate) fn paste_into_question(&mut self, pasted: &str) {
        if let Some(Question::Add(_, field) | Question::Rename(_, field)) =
            &mut self.account_dialog.question
        {
            field.insert(pasted);
        }
    }

    /// Said below the accounts while the row `choice` has the keys. The accounts leave `rows` for
    /// it.
    pub(crate) fn about_choice(
        &self,
        choice: Choice,
        look: Look,
        (room, rows): (usize, usize),
    ) -> Vec<Said> {
        let theme = look.theme;
        let text = |text: &str| wrapped(text, theme.fg(Hue::Text), room);
        let key = match choice {
            Choice::Add(kind) => {
                let title = kind.title();
                return text(&say!(
                    "{title} signs in to it here. It shares your settings and skills, but not the login and the conversations.",
                    title
                ));
            }
            Choice::Account(key) => key,
        };
        let account = self.accounts().find(key);
        if let Some(left) = account.filter(|account| account.is_left_over) {
            return text(&about_left(left));
        }
        let name = account.map_or("", |it| &it.name);
        let is_chosen = self.accounts().chosen(key.kind) == key;
        let others = self.accounts().of(key.kind).filter(|it| it.key != key);
        let others: Vec<_> = others.filter(|it| it.running > 0).collect();
        let stays = match others[..] {
            [] => None,
            [other] => Some(say!(
                one "{count} running task stays with {name}.",
                many "{count} running tasks stay with {name}.",
                count = other.running,
                name = other.name
            )),
            _ => Some(say!("The running tasks keep their accounts.").to_owned()),
        };
        let then = match (stays.is_some(), is_chosen) {
            (false, true) => say!("New tasks use {name}.", name),
            (false, false) => say!("New tasks will use {name}.", name),
            (true, true) => say!("New ones use {name}.", name),
            (true, false) => say!("New ones will use {name}.", name),
        };
        let mut said = text(&nook_words::sentences(stays.into_iter().chain([then])));
        if !self.accounts().has_several(key.kind) {
            return said;
        }
        let answer = usage_of(self, key).and_then(|usage| usage.answer.as_ref());
        let why = match answer.map(|it| &it.finding) {
            Some(Finding::Unavailable { reason, .. }) if !is_chosen => {
                wrapped(&said_by_daemon(reason), theme.fg(Hue::Dim), room)
            }
            _ => Vec::new(),
        };
        let left = rows.saturating_sub(said.len() + why.len());
        let doubts: Vec<_> = self.accounts().doubts(key.kind).collect();
        let doubts = in_rows(
            &doubts,
            &self.machines[self.usage_on()]
                .machine
                .commands_in(say!("`nook account list` tells the rest.")),
            room,
            left.clamp(LEAST_DOUBT_ROWS, DOUBT_ROWS),
        );
        let doubts = doubts.into_iter();
        said.extend(doubts.map(|row| (row, theme.bold(Hue::Yellow))));
        said.extend(why);
        said
    }

    pub(crate) fn about_question(&self, question: &Question, look: Look, room: usize) -> Vec<Said> {
        let name = |key| self.accounts().find(key).map_or("", |it| &it.name);
        let says = match question {
            Question::Add(kind, _) => say!(
                "The name of the new account of {title}:",
                title = kind.title()
            ),
            Question::Rename(key, _) => say!("Another name of {name}:", name = name(*key)),
            Question::Remove(key) if self.is_left_over(*key) => {
                let what = if signs_out(key.kind) {
                    say!("Its login may stay valid if nook cannot sign out of it.")
                } else {
                    only_deletes()
                };
                say!(
                    "Delete what is left of {name}? {what}",
                    name = name(*key),
                    what
                )
            }
            Question::Remove(key) => {
                let is_chosen = self.accounts().chosen(key.kind) == *key;
                let then = is_chosen.then(|| say!("New tasks then use default."));

                let what = if signs_out(key.kind) {
                    say!(
                        "nook signs out of it and deletes its folder. A task whose conversation began in it cannot be resumed then."
                    )
                } else {
                    only_deletes()
                };
                let asks = say!("Remove {name}? {what}", name = name(*key), what);
                nook_words::sentences([Some(&*asks), then].into_iter().flatten())
            }
        };
        wrapped(&says, look.theme.bold(Hue::Yellow), room)
    }

    fn is_left_over(&self, key: AccountKey) -> bool {
        self.accounts().find(key).is_some_and(|it| it.is_left_over)
    }

    pub(crate) fn buttons_of_choice(&self, choice: Option<Choice>) -> Vec<Button> {
        let mut all = Vec::new();
        match choice {
            Some(Choice::Add(_)) => all.push(Button::new(KeyCode::Enter, "enter", say!("Add"))),
            Some(Choice::Account(key)) if self.is_left_over(key) => {
                all.push(Button::new(KeyCode::Char('D'), "D", say!("Delete")));
            }
            Some(Choice::Account(key)) => {
                if self.accounts().chosen(key.kind) != key {
                    all.push(Button::new(
                        KeyCode::Enter,
                        "enter",
                        say!("Use", as "an account"),
                    ));
                }
                if key.id.is_some() {
                    all.push(Button::new(KeyCode::Char('e'), "e", say!("Rename")));
                    all.push(Button::new(KeyCode::Char('D'), "D", say!("Remove")));
                }
            }
            None => {}
        }
        all.push(Button::new(KeyCode::Char('r'), "r", say!("Ask again")));
        all.push(Button::new(KeyCode::Esc, "esc", say!("Close")));
        all
    }
}

impl Question {
    pub(crate) fn field_rows(&self) -> u16 {
        u16::from(!matches!(self, Self::Remove(_)))
    }

    pub(crate) fn buttons(&self) -> [Button; 2] {
        let enter = |name| Button::new(KeyCode::Enter, "enter", name);
        let enter = match self {
            Self::Add(..) => enter(say!("Sign in")),
            Self::Rename(..) => enter(say!("Rename")),
            Self::Remove(_) => enter(say!("Remove")).filled(Hue::Red),
        };
        [enter, Button::new(KeyCode::Esc, "esc", say!("Back"))]
    }

    pub(crate) fn draw_field(&mut self, ui: &mut Ui<'_>, area: Rect) -> Option<(u16, u16)> {
        let theme = ui.theme();
        match self {
            Self::Add(_, field) | Self::Rename(_, field) => {
                let row = area.row(0);
                ui.fill(row, Hue::Surface);
                field.draw(&mut ui.canvas, row, &theme)
            }
            Self::Remove(_) => None,
        }
    }
}

fn about_left(account: &AccountReport) -> String {
    say!(
        "Adding or removing {name} did not come to its end, so no agent uses it. D deletes what is left.",
        name = account.name
    )
}

pub(crate) type Said = (String, Style);

fn wrapped(text: &str, style: Style, room: usize) -> Vec<Said> {
    let rows = wrap_between_words(text, room, ROWS).into_iter();
    rows.map(|row| (row, style)).collect()
}

/// If the `doubts` need more than `rows` rows, the end says with `more` where the rest is.
fn in_rows(doubts: &[String], more: &str, room: usize, rows: usize) -> Vec<String> {
    let all = doubts.iter();
    // One row more than there can be shows that they need it.
    let all = all.flat_map(|doubt| wrap_between_words(doubt, room, rows + 1));
    let all: Vec<_> = all.collect();
    if all.len() <= rows {
        return all;
    }
    let more = wrap_between_words(more, room, rows);
    let mut said = Vec::new();
    for doubt in doubts {
        said.extend(wrap_between_words(
            doubt,
            room,
            rows - more.len() - said.len(),
        ));
    }
    said.extend(more);
    said
}

#[cfg(test)]
mod tests;
