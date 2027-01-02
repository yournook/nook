//! What macOS tells the person while the app is not in front: tasks that need them or that Nook has
//! merged, and devices that were paired. Tasks that need them are also heard, wherever the person
//! is. The Dock has the number of them.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, Global, SharedString,
    SystemNotification, Task, Window,
};
use nook_app_link::Device;
use nook_app_model::card::{Card, Now};
use nook_app_model::clean::one_line;
use nook_app_model::nook_client::ui_settings::Setting;
use nook_app_model::{Scope, Snapshot, TaskKey};
use nook_words::say;

use crate::devices::{Devices, Paired};
use crate::nook::{Nook, NookEvent};
use crate::settings::is_on;
use crate::{shell, window};

/// For how long other tasks are gathered after the first one. The time is fixed, so that a steady
/// stream of tasks cannot hold it up.
const GATHER: Duration = Duration::from_secs(2);
const DEVICES: &str = "devices";
const SEVERAL: &str = "several";
const MERGED: &str = "merged";

struct Notices {
    /// Since the first of them, a timer runs.
    gathered: Vec<TaskKey>,
    /// By nook, gathered in the same time.
    merged: Vec<TaskKey>,
    timer: Option<Task<()>>,
    /// What each notice is about.
    shown: HashMap<SharedString, TaskKey>,
    count: usize,
}

struct TheNotices(#[expect(dead_code, reason = "keeps it")] Entity<Notices>);

impl Global for TheNotices {}

pub fn follow(cx: &mut App) {
    let notices = cx.new(|cx: &mut Context<Notices>| {
        let nook = Nook::of(cx);
        cx.subscribe(&nook, |notices, _, event, cx| {
            match event {
                NookEvent::Waiting(tasks) => notices.gathered.extend_from_slice(tasks),
                NookEvent::Merged(tasks) => notices.merged.extend_from_slice(tasks),
                NookEvent::Ticked => return,
            }
            notices.gather(cx);
        })
        .detach();
        cx.observe(&nook, |notices, nook, cx| {
            let count = nook.read(cx).snapshot().needs_you();
            if std::mem::replace(&mut notices.count, count) != count {
                number_in_the_dock(count);
            }
        })
        .detach();
        // Also if the person looks at the app: it can be somebody else's device.
        cx.subscribe(&Devices::of(cx), |_, _, Paired(device), cx| {
            cx.show_system_notification(of_device(device));
        })
        .detach();
        Notices {
            gathered: Vec::new(),
            merged: Vec::new(),
            timer: None,
            shown: HashMap::new(),
            count: 0,
        }
    });
    let chosen = notices.clone();
    cx.on_system_notification_response(move |response, cx| {
        let task = chosen.read(cx).shown.get(&response.tag).cloned();
        window::bring_to(move |window, cx| go_to(&response.tag, task, window, cx), cx);
    });
    cx.set_global(TheNotices(notices));
}

/// What the notice was about.
fn go_to(tag: &str, task: Option<TaskKey>, window: &mut Window, cx: &mut App) {
    match task {
        Some(key) => shell::open_task(key, window, cx),
        None if tag == DEVICES => crate::screens::devices::open(window, cx),
        None => shell::with(window, cx, |shell, window, cx| {
            shell.go_to(Scope::All, window, cx);
        }),
    }
}

impl Notices {
    fn gather(&mut self, cx: &mut Context<Self>) {
        if self.timer.is_none() {
            self.timer = Some(cx.spawn(async move |notices, cx| {
                cx.background_executor().timer(GATHER).await;
                let _ = notices.update(cx, Self::tell);
            }));
        }
    }

    fn tell(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        let gathered = std::mem::take(&mut self.gathered);
        let merged = std::mem::take(&mut self.merged);
        let nook = Nook::read(cx);
        let merged = of_merged(&merged, nook.snapshot());
        let needs_you = of_tasks(&gathered, nook.snapshot(), nook.now());
        if needs_you.is_some() && is_on(Setting::Sound, cx) {
            sound(cx);
        }
        if !is_on(Setting::Desktop, cx) {
            return;
        }
        // Who looks at the app sees it there.
        let looks_at = |window: AnyWindowHandle, cx: &mut Context<Self>| {
            let is_visible = window.update(cx, |_, window, _| window.is_visible());
            is_visible.unwrap_or(false)
        };
        if cx
            .active_window()
            .is_some_and(|window| looks_at(window, cx))
        {
            return;
        }
        for (notice, key) in merged.into_iter().chain(needs_you) {
            if let Some(key) = key {
                self.shown.insert(notice.tag.clone(), key);
            }
            cx.show_system_notification(notice);
        }
    }
}

/// With the task if it is about one.
type Notice = (SystemNotification, Option<TaskKey>);

fn notice(tag: String, title: String, body: String) -> SystemNotification {
    SystemNotification {
        tag: tag.into(),
        title: title.into(),
        body: body.into(),
        actions: Vec::new(),
    }
}

fn of_merged(merged: &[TaskKey], snapshot: &Snapshot) -> Option<Notice> {
    match merged {
        [] => None,
        [key] => {
            let project = snapshot.project(&key.project)?;
            let title = say!("nook merged task {id}", id = key.task);
            let task = one_line(&project.task(key.task)?.title());
            let body = format!("{} · {task}", one_line(&project.label));
            let tag = format!("{MERGED}/{}/{}", key.project, key.task);
            Some((notice(tag, title, body), Some(key.clone())))
        }
        several => {
            let title = say!(
                one "nook merged {count} task",
                many "nook merged {count} tasks",
                count = several.len()
            );
            Some((notice(MERGED.to_owned(), title, String::new()), None))
        }
    }
}

/// `None` if none of them needs the person anymore.
fn of_tasks(gathered: &[TaskKey], snapshot: &Snapshot, now: Now<'_>) -> Option<Notice> {
    let mut waiting: Vec<_> = gathered
        .iter()
        .filter_map(|key| Some((key, snapshot.task(key).filter(|task| task.needs_person())?)))
        .collect();
    waiting.sort_by_key(|(key, _)| key.task);
    waiting.dedup_by(|one, other| one.0 == other.0);
    match waiting.as_slice() {
        [] => None,
        [(key, task)] => {
            let project = snapshot.project(&key.project);
            let label = project.map_or_else(String::new, |project| one_line(&project.label));
            let reason = Card::of(task, now).reason;
            let body = format!("{label} · {} · {reason}", say!("Task {id}", id = key.task));
            let tag = format!("{}/{}", key.project, key.task);
            Some((
                notice(tag, one_line(&task.title()), body),
                Some((*key).clone()),
            ))
        }
        several => {
            let title = say!("{number} tasks need you", number = several.len());
            Some((notice(SEVERAL.to_owned(), title, String::new()), None))
        }
    }
}

fn of_device(device: &Device) -> SystemNotification {
    SystemNotification {
        tag: DEVICES.into(),
        title: say!("{name} is paired with this Mac", name = device.name).into(),
        body: say!("If that was not you, remove it in Devices.").into(),
        actions: Vec::new(),
    }
}

/// The one that the person has chosen for alerts in the settings of macOS.
#[cfg(not(test))]
fn sound(_: &mut App) {
    objc2_app_kit::NSBeep();
}

/// Nobody wants to hear the tests.
#[cfg(test)]
fn sound(cx: &mut App) {
    cx.default_global::<tests::Sounds>().0 += 1;
}

fn number_in_the_dock(count: usize) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;
    if let Some(main) = MainThreadMarker::new() {
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        NSApplication::sharedApplication(main)
            .dockTile()
            .setBadgeLabel(label.as_deref());
    }
}

#[cfg(test)]
mod tests;
