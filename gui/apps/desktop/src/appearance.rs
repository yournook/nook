//! Light or dark, as the system has it or as the person wants it for this app.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use gpui::{App, Global, WindowAppearance};

use crate::ui::theme::Theme;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

struct Chosen {
    appearance: Appearance,
    file: PathBuf,
}

impl Global for Chosen {}

impl Appearance {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "As the system",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// As it is in the file.
    fn word(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn read(file: &Path) -> Self {
        let text = fs::read_to_string(file).unwrap_or_default();
        let mut all = Self::ALL.into_iter();
        all.find(|it| it.word() == text.trim()).unwrap_or_default()
    }

    fn write(self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            let mut private = fs::DirBuilder::new();
            private.recursive(true).mode(0o700).create(dir)?;
        }
        fs::write(file, self.word())
    }

    #[must_use]
    pub fn chosen(cx: &App) -> Self {
        cx.global::<Chosen>().appearance
    }

    /// For every window, at once. It fails if it is not kept for the next time.
    pub fn choose(self, cx: &mut App) -> io::Result<()> {
        cx.global_mut::<Chosen>().appearance = self;
        show(cx);
        self.write(&cx.global::<Chosen>().file)
    }
}

/// Shows the app as the person chose it the last time. These are the own files of the app.
pub fn start(files: &Path, cx: &mut App) {
    let file = files.join("appearance");
    let appearance = Appearance::read(&file);
    cx.set_global(Chosen { appearance, file });
    show(cx);
}

fn show(cx: &mut App) {
    // The system draws the edge of a window and its lists.
    cx.set_window_appearance(match Appearance::chosen(cx) {
        Appearance::System => None,
        Appearance::Light => Some(WindowAppearance::Light),
        Appearance::Dark => Some(WindowAppearance::Dark),
    });
    follow(cx.window_appearance(), cx);
}

/// What the system has counts only if the person chose nothing.
pub fn follow(system: WindowAppearance, cx: &mut App) {
    cx.set_global(match Appearance::chosen(cx) {
        Appearance::System => Theme::of(system),
        Appearance::Light => Theme::light(),
        Appearance::Dark => Theme::dark(),
    });
    cx.refresh_windows();
}
