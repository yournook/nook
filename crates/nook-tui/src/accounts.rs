//! The accounts in the dialog of the usage: which one new agents use, and adding, renaming, and
//! removing one.
//!
//! The daemon keeps the accounts, and its next message shows what became of a request.

use std::time::Duration;

use nook_protocol::account::{AccountKey, AccountList, AccountName, AccountReport, Override};
use nook_protocol::config::Kind;
use nook_protocol::protocol::Request;
use nook_protocol::usage::{Finding, Usage};

use crate::app::{App, Bottom};
use crate::asker::{Ask, Then};
use crate::field::{Field, Typed};
use crate::input::LETTER_HINT;
use crate::machine::MachineId;
use crate::parts::{Button, Look};
use crate::text::wrap_words;
use crate::theme::Hue;
use crate::ui::{Area, Ui};
use crate::usage::usage_of;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;

/// The most rows of one sentence below the accounts.
const ROWS: usize = 3;

/// The most rows of all sentences together about why the choice has no effect. If the accounts
/// need the room, there are fewer, but never less than the other number.
const DOUBT_ROWS: usize = 6;
const LEAST_DOUBT_ROWS: usize = 2;

/// What is said in place of the sentences for which there is no room.
const MORE_DOUBTS: &str = "`nook account list` tells the rest.";

/// For how long the numbers of the accounts that new agents do not use are recent enough, so
/// that opening the dialog again does not start their agents again.
const RECENT: Duration = Duration::from_mins(5);

/// What the question about removing an account says if its agent [cannot sign out](signs_out).
const ONLY_DELETES: &str = "nook deletes its logins and conversations, but cannot sign out, so the \
                            logins may stay valid at the providers.";

/// Whether the agent of `kind` signs out before the home of an account is deleted.
fn signs_out(kind: Kind) -> bool {
    kind.login().is_none_or(|login| login.sign_out.is_some())
}

/// What the dialog keeps while it is open.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct AccountsDialog {
    /// The row with the keys, once the user has moved to one.
    at: Option<Choice>,
    pub(crate) question: Option<Question>,
}

/// A row that the user can choose.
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

/// What the user is asked before something is done.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Question {
    /// The name of a new account.
    Add(Kind, Field),
    /// Another name of an account.
    Rename(AccountKey, Field),
    Remove(AccountKey),
}

impl App {
    /// The machine that the usage and the accounts are of: that of the open dialog about them, or
    /// else that of the shown project.
    pub(crate) fn usage_on(&self) -> MachineId {
        { self.shows_usage }.unwrap_or(self.spaces.shown().project.machine)
    }

    pub(crate) fn accounts(&self) -> &AccountList {
        &self.machines[self.usage_on()].accounts
    }

    /// `None` without a connection to the daemon.
    pub(crate) fn usages(&self) -> Option<&Vec<Usage>> {
        self.machines[self.usage_on()].usage.as_ref()
    }

    /// What decides in place of the choice about the login of a new agent of `kind` in the project
    /// that is shown.
    pub(crate) fn decider(&self, kind: Kind) -> Option<&Override> {
        let shown = &self.spaces.shown().label;
        let mut overrides = self.accounts().overrides.iter();
        overrides.find(|it| {
            let projects = it.projects.as_ref();
            it.kind == kind && projects.is_none_or(|projects| projects.contains(shown))
        })
    }

    /// The account that Nook gives a new agent of `kind` in the project that is shown.
    pub(crate) fn account_of_new(&self, kind: Kind) -> AccountKey {
        match self.decider(kind) {
            Some(_) => kind.into(),
            None => self.accounts().chosen(kind),
        }
    }

    /// Opens the dialog. The accounts that new agents do not use are asked only now, and the
    /// daemon looks again for what decides in place of a choice, and for the kinds that the projects
    /// use and that cannot tell their usage.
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

    /// Whether the accounts of `kind` are in the dialog: a project uses it, or the user added one.
    pub(crate) fn shows_accounts_of(&self, kind: Kind) -> bool {
        let mut usages = self.usages().into_iter().flatten();
        usages.any(|usage| usage.kind == kind && usage.is_used())
            || self.accounts().without_usage.contains(&kind)
            || self.accounts().of(kind).nth(1).is_some()
    }

    /// The rows that the user can choose, from above.
    pub(crate) fn account_choices(&self) -> Vec<Choice> {
        let kinds = Kind::all().filter(|kind| self.shows_accounts_of(*kind));
        let of = |kind| {
            let accounts = self.accounts().of(kind).map(|it| Choice::Account(it.key));
            let adds = self.accounts().of(kind).next().map(|_| Choice::Add(kind));
            accounts.chain(adds)
        };
        kinds.flat_map(of).collect()
    }

    /// The row with the keys. At first that is the account that new agents use.
    pub(crate) fn account_choice(&self) -> Option<Choice> {
        let all = self.account_choices();
        let at = self.account_dialog.at.filter(|at| all.contains(at));
        let used = |first: &Choice| Choice::Account(self.accounts().chosen(first.kind()));
        at.or_else(|| all.first().map(used))
    }

    /// Gives the row of the account `key` the keys.
    pub(crate) fn choose_account(&mut self, key: AccountKey) {
        self.account_dialog.at = Some(Choice::Account(key));
    }

    /// Moves the keys by `steps` rows.
    pub(crate) fn step_account(&mut self, steps: isize) {
        let all = self.account_choices();
        let at = all.iter().position(|it| Some(*it) == self.account_choice());
        let to = at.unwrap_or(0).saturating_add_signed(steps);
        if let Some(last) = all.len().checked_sub(1) {
            self.account_dialog.at = Some(all[to.min(last)]);
        }
    }

    /// A click chooses a row, and another one does the same as `enter`.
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

    /// Whether the account `key` is complete. If not, the user is told what can be done with it.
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

    /// Does what `key` does with the accounts.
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
                if let Some(account) = self.own_account(key, "renamed")
                    && self.is_usable(key)
                {
                    let field = Field::line().with(&account.name);
                    self.account_dialog.question = Some(Question::Rename(key, field));
                }
            }
            (KeyCode::Char('D'), Some(Choice::Account(key))) => {
                let Some(account) = self.own_account(key, "removed") else {
                    return;
                };
                if account.running > 0 {
                    let why = "is used by a running agent. It can be removed after that has ended.";
                    self.bottom = Bottom::Wrong(format!("{} {why}", account.name));
                } else {
                    self.account_dialog.question = Some(Question::Remove(key));
                }
            }
            (KeyCode::Char(char), _) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }

    /// The account `key`, or `None` after saying why it cannot be `changed`.
    fn own_account(&mut self, key: AccountKey, changed: &str) -> Option<AccountReport> {
        let account = self.accounts().find(key).cloned();
        if key.id.is_none() {
            let why = "is your login without nook, so it cannot be";
            self.bottom = Bottom::Wrong(format!("default {why} {changed}."));
            return None;
        }
        account
    }

    /// Does what `key` does in `question`. Returns it if it stays open.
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
            let title = kind.title();
            let why = format!("There is an account {} of {title} already.", name.as_str());
            self.bottom = Bottom::Wrong(why);
            return Some(question);
        }
        match own {
            Some(account) => self.asks_about_accounts(Request::RenameAccount { account, name }),
            None => self.begin_sign_in(kind, name),
        }
        None
    }

    /// Pastes into the field of the question, if one is open.
    pub(crate) fn paste_into_question(&mut self, pasted: &str) {
        if let Some(Question::Add(_, field) | Question::Rename(_, field)) =
            &mut self.account_dialog.question
        {
            field.insert(pasted);
        }
    }

    /// What is said below the accounts while the row `choice` has the keys: what changes and
    /// what does not. The accounts leave `rows` for it.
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
                return text(&format!(
                    "{title} signs in to it here. It shares your settings and skills, but not \
                     the login and the conversations."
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
            [] => String::new(),
            [AccountReport { running: 1, .. }] => {
                format!("1 running task stays with {}. ", others[0].name)
            }
            [other] => format!("{} running tasks stay with {}. ", other.running, other.name),
            _ => "The running tasks keep their accounts. ".to_owned(),
        };
        let new = if stays.is_empty() { "tasks" } else { "ones" };
        let will = if is_chosen { "use" } else { "will use" };
        let mut said = text(&format!("{stays}New {new} {will} {name}."));
        if !self.accounts().has_several(key.kind) {
            return said;
        }
        // The dialog says it of the one that new agents use anyway.
        let answer = usage_of(self, key).and_then(|usage| usage.answer.as_ref());
        let why = match answer.map(|it| &it.finding) {
            Some(Finding::Unavailable { reason, .. }) if !is_chosen => {
                wrapped(reason, theme.fg(Hue::Dim), room)
            }
            _ => Vec::new(),
        };
        let left = rows.saturating_sub(said.len() + why.len());
        let doubts: Vec<_> = self.accounts().doubts(key.kind).collect();
        let doubts = in_rows(
            &doubts,
            &self.machines[self.usage_on()]
                .machine
                .commands_in(MORE_DOUBTS),
            room,
            left.clamp(LEAST_DOUBT_ROWS, DOUBT_ROWS),
        );
        let doubts = doubts.into_iter();
        said.extend(doubts.map(|row| (row, theme.bold(Hue::Yellow))));
        said.extend(why);
        said
    }

    /// What the question says above its field, if it has one.
    pub(crate) fn about_question(&self, question: &Question, look: Look, room: usize) -> Vec<Said> {
        let name = |key| self.accounts().find(key).map_or("", |it| &it.name);
        let says = match question {
            Question::Add(kind, _) => format!("The name of the new account of {}:", kind.title()),
            Question::Rename(key, _) => format!("Another name of {}:", name(*key)),
            Question::Remove(key) if self.is_left_over(*key) => {
                let what = if signs_out(key.kind) {
                    "Its login may stay valid if nook cannot sign out of it."
                } else {
                    ONLY_DELETES
                };
                format!("Delete what is left of {}? {what}", name(*key))
            }
            Question::Remove(key) => {
                let is_chosen = self.accounts().chosen(key.kind) == *key;
                let then = if is_chosen {
                    " New tasks then use default."
                } else {
                    ""
                };
                let what = if signs_out(key.kind) {
                    "nook signs out of it and deletes its folder. A task whose conversation began \
                     in it cannot be resumed then."
                } else {
                    ONLY_DELETES
                };
                format!("Remove {}? {what}{then}", name(*key))
            }
        };
        wrapped(&says, look.theme.bold(Hue::Yellow), room)
    }

    fn is_left_over(&self, key: AccountKey) -> bool {
        self.accounts().find(key).is_some_and(|it| it.is_left_over)
    }

    /// What can be done with the row `choice`.
    pub(crate) fn buttons_of_choice(&self, choice: Option<Choice>) -> Vec<Button> {
        let mut all = Vec::new();
        match choice {
            Some(Choice::Add(_)) => all.push(Button::new(KeyCode::Enter, "enter", "Add")),
            Some(Choice::Account(key)) if self.is_left_over(key) => {
                all.push(Button::new(KeyCode::Char('D'), "D", "Delete"));
            }
            Some(Choice::Account(key)) => {
                if self.accounts().chosen(key.kind) != key {
                    all.push(Button::new(KeyCode::Enter, "enter", "Use"));
                }
                if key.id.is_some() {
                    all.push(Button::new(KeyCode::Char('e'), "e", "Rename"));
                    all.push(Button::new(KeyCode::Char('D'), "D", "Remove"));
                }
            }
            None => {}
        }
        all.push(Button::new(KeyCode::Char('r'), "r", "Ask again"));
        all.push(Button::new(KeyCode::Esc, "esc", "Close"));
        all
    }
}

impl Question {
    /// The rows of its field.
    pub(crate) fn field_rows(&self) -> u16 {
        u16::from(!matches!(self, Self::Remove(_)))
    }

    pub(crate) fn buttons(&self) -> [Button; 2] {
        let enter = |name| Button::new(KeyCode::Enter, "enter", name);
        let enter = match self {
            Self::Add(..) => enter("Sign in"),
            Self::Rename(..) => enter("Rename"),
            Self::Remove(_) => enter("Remove").filled(Hue::Red),
        };
        [enter, Button::new(KeyCode::Esc, "esc", "Back")]
    }

    /// Draws the field in the first row of `area`. Returns where its cursor is.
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

/// What can be done with an `account` that is left over.
fn about_left(account: &AccountReport) -> String {
    format!(
        "Adding or removing {} did not come to its end, so no agent uses it. D deletes what is \
         left.",
        account.name
    )
}

/// A row of text below the accounts.
pub(crate) type Said = (String, Style);

fn wrapped(text: &str, style: Style, room: usize) -> Vec<Said> {
    let rows = wrap_words(text, room, ROWS).into_iter();
    rows.map(|row| (row, style)).collect()
}

/// The sentences `doubts` in at most `rows` rows. If they need more, the end says with `more` where
/// the rest is.
fn in_rows(doubts: &[String], more: &str, room: usize, rows: usize) -> Vec<String> {
    let all = doubts.iter();
    // One row more than there can be, to see that they need it.
    let all = all.flat_map(|doubt| wrap_words(doubt, room, rows + 1));
    let all: Vec<_> = all.collect();
    if all.len() <= rows {
        return all;
    }
    // The name of a host can be long.
    let more = wrap_words(more, room, rows);
    let mut said = Vec::new();
    for doubt in doubts {
        said.extend(wrap_words(doubt, room, rows - more.len() - said.len()));
    }
    said.extend(more);
    said
}

#[cfg(test)]
mod tests;
