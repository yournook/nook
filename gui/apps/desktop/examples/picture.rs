//! Draws the app to a file, without a window: `picture OUT.png [dark] [WIDTHxHEIGHT] [KEY…]`.
//! It follows the daemon in `NOOK_APP_HOME`. `text:WORDS` types words, `click:X,Y`
//! clicks there, `hold:cmd` holds that key, `wait` waits for answers, and `pair:NAME` is a phone that scans a new code and then
//! connects. `NOOK_PICTURE_UPDATE` is a program that says what `nook self` would, and without it the
//! app is a build for developers.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, AppContext as _, HeadlessAppContext, KeyUpEvent, Keystroke, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, point, px, size,
};
use nook_app::devices::Devices;
use nook_app::home::{home, own_files};
use nook_app::nook::Nook;
use nook_app::screens::quit::quit;
use nook_app::shell::Shell;
use nook_app::ui::theme::Theme;
use nook_app::updates::{self, Installed};
use nook_app::{keys, set_up, settings};
use nook_app_link::{PrivateKey, RemoteComputer};
use nook_app_model::LocalDaemon;
use nook_app_model::nook_client::update::{Program, Version};

/// A daemon of the same computer has answered by then.
const WAIT: Duration = Duration::from_millis(900);

fn main() -> anyhow::Result<()> {
    let mut words: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(!words.is_empty(), "Say where the picture goes.");
    let out = words.remove(0);
    let is_dark = words.first().is_some_and(|word| word == "dark");
    if is_dark {
        words.remove(0);
    }
    let asked = words.first().and_then(|word| word.split_once('x'));
    let asked = asked.and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)));
    let (width, height) = asked.unwrap_or((1280., 800.));
    if asked.is_some() {
        words.remove(0);
    }
    let home = home().map_err(anyhow::Error::msg)?;
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        set_up(cx);
        settings::start(&LocalDaemon::new(&home), &own_files(&home), cx);
        Nook::start(&home, cx);
        nook_app::machines::start(&home, cx);
        nook_app::devices::start(&home, cx);
        updates::start_with(installed(&home), cx);
        cx.on_action(|_: &keys::Quit, cx| quit(cx));
    });
    let window = cx.open_window(size(px(width), px(height)), |window, cx| {
        cx.new(|cx| Shell::new(window, cx))
    })?;
    let window = window.into();
    if is_dark {
        cx.update(|cx| cx.set_global(Theme::dark()));
    }
    wait(window, &mut cx);
    let mut streams = Vec::new();
    for word in words {
        if word == "wait" {
            wait(window, &mut cx);
        } else if let Some(name) = word.strip_prefix("pair:") {
            streams.push(connect_as(name, &mut cx)?);
        } else if let Some(text) = word.strip_prefix("text:") {
            for char in text.chars() {
                let key = Keystroke {
                    key: char.to_string(),
                    key_char: Some(char.to_string()),
                    ..Keystroke::default()
                };
                press(key, window, &mut cx)?;
            }
        } else if word == "hold:cmd" {
            hold(Modifiers::command(), window, &mut cx)?;
        } else if let Some((x, y)) =
            { word.strip_prefix("click:") }.and_then(|at| at.split_once(','))
        {
            click(point(px(x.parse()?), px(y.parse()?)), window, &mut cx)?;
        } else {
            // A name of a key lives as long as the program.
            press(Keystroke::parse(word.leak())?, window, &mut cx)?;
        }
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))?;
    }
    wait(window, &mut cx);
    cx.capture_screenshot(window)?.save(&out)?;
    Ok(())
}

/// The app of the picture is never replaced, and never starts again.
fn installed(home: &Path) -> Option<Installed> {
    let program = PathBuf::from(std::env::var_os("NOOK_PICTURE_UPDATE")?);
    Some(Installed {
        nook: LocalDaemon::new(home).nook().clone(),
        app: home.join("nook.app"),
        own: Program {
            path: program.clone(),
            version: Version::own(),
            can_be_replaced: true,
        },
        program,
        opens: Box::new(|_| Ok(())),
    })
}

fn wait(window: AnyWindowHandle, cx: &mut HeadlessAppContext) {
    for _ in 0..6 {
        std::thread::sleep(WAIT / 6);
        // The time of the app stands still without this.
        cx.advance_clock(WAIT / 6);
        cx.run_until_parked();
        // Nothing is asked for before it is drawn.
        let _ = cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx));
    }
}

fn press(
    key: Keystroke,
    window: AnyWindowHandle,
    cx: &mut HeadlessAppContext,
) -> anyhow::Result<()> {
    let released = PlatformInput::KeyUp(KeyUpEvent {
        keystroke: key.clone(),
    });
    cx.update_window(window, |_, window, cx| {
        window.dispatch_keystroke(key, cx);
        window.dispatch_event(released, cx);
    })
}

fn hold(
    modifiers: Modifiers,
    window: AnyWindowHandle,
    cx: &mut HeadlessAppContext,
) -> anyhow::Result<()> {
    let event = PlatformInput::ModifiersChanged(ModifiersChangedEvent {
        modifiers,
        ..ModifiersChangedEvent::default()
    });
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(event, cx);
    })
}

fn click(
    position: Point<Pixels>,
    window: AnyWindowHandle,
    cx: &mut HeadlessAppContext,
) -> anyhow::Result<()> {
    let (button, click_count) = (MouseButton::Left, 1);
    let down = MouseDownEvent {
        button,
        position,
        click_count,
        ..MouseDownEvent::default()
    };
    let up = MouseUpEvent {
        button,
        position,
        click_count,
        ..MouseUpEvent::default()
    };
    let pointed = MouseMoveEvent {
        position,
        ..MouseMoveEvent::default()
    };
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(PlatformInput::MouseMove(pointed), cx);
        // Some things are there only under the pointer.
        window.draw(cx).clear(cx);
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    })
}

fn connect_as(name: &str, cx: &mut HeadlessAppContext) -> anyhow::Result<UnixStream> {
    let code = cx.update(|cx| {
        let devices = Devices::of(cx).read(cx);
        let host = devices.host().map_err(|why| anyhow::anyhow!("{why}"))?;
        anyhow::Ok(host.make_code()?)
    })?;
    let key = PrivateKey::generate()?;
    let computer = nook_app_link::pair(&code.link().parse()?, &key, name)?;
    Ok(RemoteComputer::new(key, computer, |_| {}).connect()?)
}
