use std::fs;
use std::path::{Path, PathBuf};

use gpui::{TestAppContext, VisualTestContext};
use nook_app_model::LocalDaemon;
use nook_app_model::nook_client::ui_settings::KeyAction;
use tempfile::TempDir;

use super::*;
use crate::fake::{Fake, until, window};
use crate::language::Spoken;
use crate::screens::usage::UsageDialog;
use crate::shell::tests::said;
use crate::ui::theme::ActiveTheme as _;

/// A home with this file, which the app follows.
pub(crate) fn with_file(text: &str, cx: &mut VisualTestContext) -> TempDir {
    let home = tempfile::tempdir().unwrap();
    write(&home, text);
    begin_at(&home, cx);
    home
}

/// As when the app starts there. Its own old files are in `old`.
fn begin_at(home: &TempDir, cx: &mut VisualTestContext) {
    let daemon = LocalDaemon::new(home.path()).with_program(home.path().join("nook"));
    cx.update(|_, cx| start(&daemon, &home.path().join("old"), cx));
    cx.run_until_parked();
}

fn file_of(home: &TempDir) -> PathBuf {
    LocalDaemon::new(home.path()).nook().ui_file()
}

pub(crate) fn write(home: &TempDir, text: &str) {
    let file = file_of(home);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

pub(crate) fn read(home: &TempDir) -> String {
    fs::read_to_string(file_of(home)).unwrap_or_default()
}

fn has<T: PartialEq>(wanted: &T, of: impl Fn(&InUse) -> T, cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| of(in_use(cx)) == *wanted)
}

fn keep_old(home: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(home.join("old")).unwrap();
    for (name, text) in files {
        fs::write(home.join("old").join(name), text).unwrap();
    }
}

fn old_files(home: &TempDir) -> usize {
    fs::read_dir(home.path().join("old")).unwrap().count()
}

#[gpui::test]
fn what_an_older_app_kept_is_taken_over_once(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let home = tempfile::tempdir().unwrap();
    let old = [
        ("language", "de\n"),
        ("appearance", "dark"),
        ("menu-bar", "off"),
    ];
    keep_old(home.path(), &old);
    begin_at(&home, cx);
    assert!(has(&Some(Language::German), InUse::language, cx));
    assert!(has(&Appearance::Dark, InUse::appearance, cx));
    assert!(has(&false, |it| it.is_on(Setting::MenuBar), cx));
    assert!(cx.update(|_, cx| cx.theme().is_dark));
    assert_eq!(old_files(&home), 0);
    // They were chosen only for the app.
    let look = ui_settings::look(LocalDaemon::new(home.path()).nook());
    let (terminal, wrong) = InUse::begin(&look, Interface::Terminal);
    assert_eq!((terminal.language(), wrong), (None, vec![]));

    // What the person changes after that stays so.
    let text = read(&home).replace("\"de\"", "\"fr\"");
    write(&home, &text);
    begin_at(&home, cx);
    assert!(has(&Some(Language::French), InUse::language, cx));
    assert!(has(&Appearance::Dark, InUse::appearance, cx));
}

#[gpui::test]
fn a_line_in_the_file_counts_more_than_what_an_older_app_kept(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let home = tempfile::tempdir().unwrap();
    let text = "[screen]\nlanguage = \"system\"\n";
    write(&home, text);
    // That of the system was the default, and one file is damaged.
    let old = [
        ("language", "de"),
        ("appearance", "system"),
        ("menu-bar", "o"),
    ];
    keep_old(home.path(), &old);
    begin_at(&home, cx);
    assert_eq!(read(&home), text);
    assert!(has(&None, InUse::language, cx));
    assert_eq!(old_files(&home), 0);
}

#[gpui::test]
fn a_wrong_line_of_the_person_stays_and_is_said(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let home = tempfile::tempdir().unwrap();
    let text = "[screen]\nlanguage = \"jp\"\n";
    write(&home, text);
    keep_old(home.path(), &[("language", "de")]);
    begin_at(&home, cx);
    assert_eq!(read(&home), text);
    assert!(has(&None, InUse::language, cx));
    assert_eq!(old_files(&home), 0);
    cx.simulate_keystrokes("cmd-,");
    cx.run_until_parked();
    let wrong = cx.update(|_, cx| Settings::new(look(cx), in_use(cx)).wrong().to_vec());
    assert!(
        wrong[0].starts_with("~/.nook/ui.toml, line 2: screen.language"),
        "{wrong:?}"
    );
}

#[gpui::test]
fn what_an_older_app_kept_stays_if_the_file_cannot_be_changed(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let home = tempfile::tempdir().unwrap();
    write(&home, "[screen\n");
    keep_old(home.path(), &[("language", "de")]);
    begin_at(&home, cx);
    assert_eq!(old_files(&home), 1);
    write(&home, "");
    begin_at(&home, cx);
    assert!(has(&Some(Language::German), InUse::language, cx));
    assert_eq!(old_files(&home), 0);
}

#[gpui::test]
fn what_is_changed_here_or_in_the_terminal_counts_at_once(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let home = with_file("", cx);
    let spoken = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.global::<Spoken>().0);
    cx.update(|_, cx| {
        let japanese = Value::Language(Some(Language::Japanese));
        change(Change::Set(Setting::Language, japanese), cx);
        change(Change::Set(Setting::Motion, Value::On(false)), cx);
    });
    until(cx, |cx| has(&false, |it| it.is_on(Setting::Motion), cx));
    assert_eq!(spoken(cx), Language::Japanese);
    assert!(read(&home).contains("language = \"ja\""));

    // As the terminal UI writes it.
    write(
        &home,
        "[screen]\nlanguage = \"es\"\nappearance = \"dark\"\n",
    );
    until(cx, |cx| spoken(cx) == Language::Spanish);
    assert!(has(&true, |it| it.is_on(Setting::Motion), cx));
    assert!(cx.update(|_, cx| cx.theme().is_dark));
    // A line for only the terminal is not for the app.
    write(
        &home,
        "[screen]\nmotion = false\n[tui.screen]\nlanguage = \"fr\"\n",
    );
    until(cx, |cx| has(&false, |it| it.is_on(Setting::Motion), cx));
    assert!(has(&None, InUse::language, cx));
}

#[gpui::test]
fn a_key_is_another_one_as_soon_as_the_file_says_so(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let home = with_file("", cx);
    let opens = |key: &str, cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        let is_open = shell.read_with(cx, |shell, _| shell.front::<UsageDialog>().is_some());
        if is_open {
            cx.simulate_keystrokes("escape");
        }
        is_open
    };
    assert!(opens("u", cx));
    write(
        &home,
        "[keys.board]\nusage = \"x\"\n[gui.keys.board]\nhelp = \"cmd+u\"\n",
    );
    until(cx, |cx| {
        cx.update(|_, cx| !in_use(cx).keys().of(KeyAction::Usage).is_empty()) && opens("x", cx)
    });
    assert!(!opens("u", cx));
}

#[gpui::test]
fn a_change_that_cannot_be_written_says_why_and_changes_nothing(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let home = with_file("[notify\n", cx);
    cx.update(|_, cx| change(Change::Set(Setting::Sound, Value::On(false)), cx));
    until(cx, |cx| cx.update(|_, cx| problem(cx).is_some()));
    cx.run_until_parked();
    assert!(
        said(&shell, cx).contains("ui.toml, line 1"),
        "{}",
        said(&shell, cx)
    );
    assert!(has(&true, |it| it.is_on(Setting::Sound), cx));
    assert_eq!(read(&home), "[notify\n");

    // That is over with another file, and also once the person looks at the settings again.
    write(&home, "[screen\n");
    until(cx, |cx| cx.update(|_, cx| problem(cx).is_none()));
    cx.update(|_, cx| refuse("no", cx));
    cx.simulate_keystrokes("cmd-,");
    cx.run_until_parked();
    assert!(cx.update(|_, cx| problem(cx).is_none()));
    cx.simulate_keystrokes("escape");

    // The next one that works forgets that.
    write(&home, "");
    cx.update(|_, cx| change(Change::Set(Setting::Sound, Value::On(false)), cx));
    until(cx, |cx| has(&false, |it| it.is_on(Setting::Sound), cx));
    assert!(cx.update(|_, cx| problem(cx).is_none()));
}

#[gpui::test]
fn a_wrong_line_is_said_when_it_comes(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let home = with_file("", cx);
    write(&home, "[notify]\nsuond = false\n");
    until(cx, |cx| said(&shell, cx).contains("line 2: notify.suond"));
}
