//! nook in the menu bar: how many tasks need the person, and which. The app stays there without a
//! window, unless the person does not want it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::{fs, io};

use gpui::{App, AppContext as _, Context, Entity, Global, QuitMode, Window};
use nook_app_model::TaskKey;
use nook_app_model::card::Card;
use nook_app_model::clean::one_line;
use nook_words::say;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::home;
use crate::mac::{Item, Row};
use crate::nook::Nook;
use crate::screens::new_task::NewTaskDialog;
use crate::screens::quit::quit;
use crate::shell::{self, Shell};
use crate::window;

/// How many tasks the menu lists.
const MOST: usize = 8;
/// How many letters of a title or a reason, because a menu is as wide as its longest row.
const WIDEST: usize = 60;

const KEEPS: &str = "on";
const KEEPS_NOT: &str = "off";

struct Kept {
    keeps: bool,
    file: PathBuf,
}

impl Global for Kept {}

/// As the person chose it the last time. These are the own files of the app.
pub fn start(files: &Path, cx: &mut App) {
    let file = files.join("menu-bar");
    let text = fs::read_to_string(&file).unwrap_or_default();
    let keeps = text.trim() != KEEPS_NOT;
    cx.set_global(Kept { keeps, file });
    let_end(cx);
}

/// Whether nook stays in the menu bar.
#[must_use]
pub fn keeps(cx: &App) -> bool {
    cx.global::<Kept>().keeps
}

/// From now on. It fails if it is not kept for the next time.
pub fn keep(keeps: bool, cx: &mut App) -> io::Result<()> {
    cx.global_mut::<Kept>().keeps = keeps;
    let_end(cx);
    let word = if keeps { KEEPS } else { KEEPS_NOT };
    home::keep(&cx.global::<Kept>().file, word)
}

/// Nobody finds an app that has neither a window nor an item.
fn let_end(cx: &mut App) {
    cx.set_quit_mode(if keeps(cx) {
        QuitMode::Explicit
    } else {
        QuitMode::LastWindowClosed
    });
}

struct MenuBar {
    /// With what it says.
    item: Option<(Item, String)>,
}

struct TheMenuBar(#[expect(dead_code, reason = "keeps it")] Entity<MenuBar>);

impl Global for TheMenuBar {}

/// Shows the item as long as the person wants it.
pub fn follow(cx: &mut App) {
    let menu_bar = cx.new(|cx: &mut Context<MenuBar>| {
        cx.observe(&Nook::of(cx), |it, _, cx| it.settle(cx))
            .detach();
        cx.observe_global::<Kept>(MenuBar::settle).detach();
        let mut menu_bar = MenuBar { item: None };
        menu_bar.settle(cx);
        menu_bar
    });
    cx.set_global(TheMenuBar(menu_bar));
}

impl MenuBar {
    fn settle(&mut self, cx: &mut Context<Self>) {
        if !keeps(cx) {
            self.item = None;
            return;
        }
        if self.item.is_none() {
            self.item = item(cx).map(|item| (item, String::new()));
        }
        let says = says(Nook::read(cx).snapshot().needs_you());
        if let Some((item, said)) = &mut self.item
            && *said != says
        {
            item.say(&says);
            *said = says;
        }
    }
}

fn says(needs_you: usize) -> String {
    if needs_you == 0 {
        String::new()
    } else {
        needs_you.to_string()
    }
}

fn item(cx: &App) -> Option<Item> {
    let (to_list, to_choose) = (cx.to_async(), cx.to_async());
    let listed = Rc::new(RefCell::new(Vec::new()));
    let chosen = Rc::clone(&listed);
    Item::new(
        move || {
            let rows = to_list.update(list);
            let (entries, rows) = rows.into_iter().unzip();
            listed.replace(entries);
            rows
        },
        move |at| {
            let entry = chosen.borrow().get(at).cloned();
            if let Some(entry) = entry {
                // After the menu, whose item this can end.
                { to_choose.spawn(async move |cx| cx.update(|cx| choose(entry, cx))) }.detach();
            }
        },
    )
}

/// What a click on a row opens.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Task(TaskKey),
    NewTask,
    Window,
    Quit,
}

fn list(cx: &mut App) -> Vec<(Entry, Row)> {
    // Without a window, nobody looks at the time.
    Nook::of(cx).update(cx, Nook::tick);
    let nook = Nook::read(cx);
    let snapshot = nook.snapshot();
    let waiting = snapshot.waiting().into_iter().take(MOST);
    let mut rows: Vec<_> = waiting
        .filter_map(|key| {
            let task = snapshot.task(&key)?;
            let row = Row {
                title: short(&one_line(&task.title())),
                about: short(&Card::of(task, nook.now()).reason),
                begins_part: false,
            };
            Some((Entry::Task(key), row))
        })
        .collect();
    let has_tasks = !rows.is_empty();
    let row = |title: &str, begins_part| Row {
        title: title.to_owned(),
        about: String::new(),
        begins_part,
    };
    rows.extend([
        (Entry::NewTask, row(say!("New task"), has_tasks)),
        (Entry::Window, row(say!("Open nook"), false)),
        (Entry::Quit, row(say!("Quit nook"), true)),
    ]);
    rows
}

fn short(text: &str) -> String {
    let mut letters = text.grapheme_indices(true);
    match letters.nth(WIDEST) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

fn choose(entry: Entry, cx: &mut App) {
    match entry {
        Entry::Task(key) => {
            window::bring_to(|window, cx| shell::open_task(key, window, cx), cx);
        }
        Entry::NewTask => new_task(cx),
        Entry::Window => window::bring(cx).detach(),
        Entry::Quit => quit(cx),
    }
}

/// Also if the window is away. If one was being written there, that is the one.
pub fn new_task(cx: &mut App) {
    let open = |shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>| {
        if shell.front::<NewTaskDialog>().is_none() {
            shell.new_task(window, cx);
        }
    };
    window::bring_to(move |window, cx| shell::with(window, cx, open), cx);
}

#[cfg(test)]
mod tests;
