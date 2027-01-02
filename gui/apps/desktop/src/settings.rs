//! What the person has chosen in `~/.nook/ui.toml`, as it counts in the app. How the file is read
//! and written is in [`ui_settings`], for the terminal UI too.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;

use async_channel::Sender;
use gpui::{App, Global, QuitMode, Task, Window};
use nook_app_model::LocalDaemon;
use nook_app_model::nook_client::ui_settings::{
    self, Appearance, Change, InUse, Interface, Look, Setting, Settings, Switch, Switches, Turned,
    UI_FILE, Value,
};
use nook_app_model::nook_protocol::paths::NookDir;
use nook_words::{Language, say};

use crate::screens::settings::SettingsWindow;
use crate::shell::{self, Shell};
use crate::{appearance, keys, language};

pub struct Chosen {
    /// The file, since the last change of it.
    look: Look,
    in_use: InUse,
    /// What each is now, or why that cannot be read. Empty until they were read.
    switches: BTreeMap<Switch, Result<Turned, String>>,
    /// Whose settings these are. `None` before the app has started.
    daemon: Option<LocalDaemon>,
    /// Why the last change was not written.
    problem: Option<String>,
    /// What a person changes here, until it is written.
    changes: Option<Sender<Change>>,
    _follows: Vec<Task<()>>,
}

impl Global for Chosen {}

/// Without a file yet.
pub fn begin(cx: &mut App) {
    cx.set_global(Chosen {
        look: Look::Missing,
        in_use: InUse::new(Interface::App),
        switches: BTreeMap::new(),
        daemon: None,
        problem: None,
        changes: None,
        _follows: Vec::new(),
    });
    show_all(cx);
}

/// Before the first window. `files` are the own files of the app, in which older ones kept what the
/// person had chosen.
pub fn start(daemon: &LocalDaemon, files: &Path, cx: &mut App) {
    let nook = daemon.nook();
    let look = take_over(nook, files, ui_settings::look(nook));
    let (in_use, _) = InUse::begin(&look, Interface::App);
    let (to_file, changes) = async_channel::unbounded();
    let (tell, told) = async_channel::unbounded();
    thread::spawn({
        let (nook, look) = (nook.clone(), look.clone());
        move || ui_settings::watch(&nook, look, |look| tell.send_blocking(look).is_ok())
    });
    let hears = cx.spawn(async move |cx| {
        while let Ok(look) = told.recv().await {
            cx.update(|cx| take(look, cx));
        }
    });
    let nook = nook.clone();
    let writes = cx.spawn(async move |cx| {
        while let Ok(change) = changes.recv().await {
            let nook = nook.clone();
            let before = cx.update(|cx| self::in_use(cx).clone());
            let saved = cx
                .background_executor()
                .spawn(async move { Settings::save(&nook, &before, &change) })
                .await;
            cx.update(|cx| has_saved(saved, cx));
        }
    });
    cx.set_global(Chosen {
        look,
        in_use,
        switches: BTreeMap::new(),
        daemon: Some(daemon.clone()),
        problem: None,
        changes: Some(to_file),
        _follows: vec![hears, writes],
    });
    show_all(cx);
}

/// What an older app kept in files of its own, which go away with that.
fn take_over(nook: &NookDir, files: &Path, look: Look) -> Look {
    let all = [
        ("language", Setting::Language),
        ("appearance", Setting::Appearance),
        ("menu-bar", Setting::MenuBar),
    ];
    let all = all.into_iter().filter_map(|(name, setting)| {
        let file = files.join(name);
        let text = fs::read_to_string(&file).ok()?;
        Some((file, kept(setting, text.trim()).map(|it| (setting, it))))
    });
    let (files, values): (Vec<_>, Vec<_>) = all.unzip();
    let values: Vec<_> = values.into_iter().flatten().collect();
    let look = if values.is_empty() {
        look
    } else {
        match Settings::take_kept(nook, &values) {
            Ok(now) => now,
            Err(why) => {
                // The next start tries it again.
                eprintln!("{why}.");
                return look;
            }
        }
    };
    for file in files {
        // If it stays, it says the same the next time.
        let _ = fs::remove_file(file);
    }
    look
}

fn kept(setting: Setting, word: &str) -> Option<Value> {
    Some(match (setting, word) {
        (Setting::Language, tag) => Value::Language(Some(Language::of_tag(tag)?)),
        (Setting::Appearance, "light") => Value::Appearance(Appearance::Light),
        (Setting::Appearance, "dark") => Value::Appearance(Appearance::Dark),
        (Setting::MenuBar, "off") => Value::On(false),
        _ => return None,
    })
}

#[must_use]
pub fn in_use(cx: &App) -> &InUse {
    &cx.global::<Chosen>().in_use
}

/// The file as it is now.
#[must_use]
pub fn look(cx: &App) -> &Look {
    &cx.global::<Chosen>().look
}

#[must_use]
pub fn problem(cx: &App) -> Option<&str> {
    cx.global::<Chosen>().problem.as_deref()
}

#[must_use]
pub fn is_on(setting: Setting, cx: &App) -> bool {
    in_use(cx).is_on(setting)
}

/// `None` until it was read.
#[must_use]
pub fn switch(switch: Switch, cx: &App) -> Option<&Result<Turned, String>> {
    cx.global::<Chosen>().switches.get(&switch)
}

/// Somebody else can have changed them since the last time.
pub fn read_switches(cx: &mut App) {
    with_switches(
        |switches| {
            let all = Switch::ALL.into_iter();
            Ok(all.map(|it| (it, switches.look(it))).collect())
        },
        cx,
    );
}

pub fn turn(switch: Switch, on: bool, cx: &mut App) {
    with_switches(
        move |switches| Ok(vec![(switch, Ok(switches.turn(switch, on)?))]),
        cx,
    );
}

type Looks = Vec<(Switch, Result<Turned, String>)>;

/// An error is about the change, and what was there stays as it was known.
fn with_switches(
    does: impl FnOnce(&Switches) -> Result<Looks, String> + Send + 'static,
    cx: &mut App,
) {
    let Some(daemon) = cx.global::<Chosen>().daemon.clone() else {
        return;
    };
    let now = cx.background_executor().spawn(async move {
        does(&Switches {
            nook: daemon.nook().clone(),
            at_login: daemon.at_login(),
        })
    });
    let takes = cx.spawn(async move |cx| {
        let now = now.await;
        cx.update(|cx| {
            let chosen = cx.global_mut::<Chosen>();
            match now {
                Ok(now) => chosen.switches.extend(now),
                Err(why) => chosen.problem = Some(format!("{why}.")),
            }
        });
    });
    takes.detach();
}

/// Writes it to the file, and then it counts.
pub fn change(change: Change, cx: &mut App) {
    let chosen = cx.global_mut::<Chosen>();
    chosen.problem = None;
    if let Some(changes) = &chosen.changes {
        // Who reads it is there as long as this.
        let _ = changes.try_send(change);
    }
}

/// Says why something cannot be changed, as if the file had refused it.
pub fn refuse(why: &str, cx: &mut App) {
    cx.global_mut::<Chosen>().problem = Some(format!("{why}."));
}

/// The person goes on to something else.
pub fn forget_problem(cx: &mut App) {
    cx.global_mut::<Chosen>().problem = None;
}

/// In the editor that the person has for text. macOS knows none for the ending of this file.
pub fn open_file(window: &mut Window, cx: &mut App) {
    let Some(daemon) = &cx.global::<Chosen>().daemon else {
        return;
    };
    let file = daemon.nook().ui_file();
    let opens = cx.background_executor().spawn(async move {
        let mut open = Command::new("/usr/bin/open");
        open.arg("-t").arg(file).status()
    });
    let opens = window.spawn(cx, async move |cx| {
        if !opens.await.is_ok_and(|status| status.success()) {
            let says = say!(
                "macOS did not open {file}. Open it in an editor.",
                file = UI_FILE
            );
            // The window can be closed by now.
            let _ = cx.update(|window, cx| shell::warn(says, window, cx));
        }
    });
    opens.detach();
}

fn has_saved(saved: Result<Look, String>, cx: &mut App) {
    match saved {
        Ok(look) => take(look, cx),
        Err(why) => {
            let why = format!("{why}.");
            cx.global_mut::<Chosen>().problem = Some(why.clone());
            let shell = Shell::current(cx);
            if shell.is_none_or(|it| it.read(cx).front::<SettingsWindow>().is_none()) {
                tell(why, cx);
            }
        }
    }
}

fn take(look: Look, cx: &mut App) {
    let chosen = cx.global_mut::<Chosen>();
    if chosen.look == look {
        return;
    }
    let before = chosen.in_use.clone();
    let said = chosen.in_use.change(&look);
    chosen.look = look;
    // It was about the file from before.
    chosen.problem = None;
    let now = chosen.in_use.clone();
    let differs = |setting| before.value(setting) != now.value(setting);
    if before.keys() != now.keys() {
        keys::bind(now.keys(), cx);
    }
    if differs(Setting::Language) {
        language::speak(now.language(), cx);
    }
    if differs(Setting::Language) || before.keys() != now.keys() {
        keys::set_menus(cx);
    }
    if differs(Setting::Appearance) {
        appearance::show(cx);
    }
    let_end(cx);
    cx.refresh_windows();
    if let Some(wrong) = said.wrong.first() {
        tell(format!("{wrong}."), cx);
    }
}

fn show_all(cx: &mut App) {
    let now = in_use(cx).clone();
    keys::bind(now.keys(), cx);
    language::speak(now.language(), cx);
    keys::set_menus(cx);
    appearance::show(cx);
    let_end(cx);
}

/// Nobody finds an app that has neither a window nor an item in the menu bar.
fn let_end(cx: &mut App) {
    cx.set_quit_mode(if is_on(Setting::MenuBar, cx) {
        QuitMode::Explicit
    } else {
        QuitMode::LastWindowClosed
    });
}

fn tell(text: String, cx: &mut App) {
    if let Some(window) = cx.windows().first().copied() {
        // It can be closed by now.
        let _ = window.update(cx, |_, window, cx| shell::warn(text, window, cx));
    }
}

#[cfg(test)]
pub(crate) mod tests;
