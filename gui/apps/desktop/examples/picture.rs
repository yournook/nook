//! Draws the app to a file, without a window: `picture OUT.png [dark] [WIDTHxHEIGHT] [KEY…]`.
//! It follows the daemon in `NOOK_APP_HOME`. `text:WORDS` types words, `click:X,Y`
//! clicks there, and `wait` waits for answers.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AppContext as _, HeadlessAppContext, KeyUpEvent, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, point, px, size,
};
use nook_app::home::home;
use nook_app::nook::Nook;
use nook_app::set_up;
use nook_app::shell::Shell;
use nook_app::ui::theme::Theme;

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
        Nook::start(&home, cx);
        nook_app::devices::start(&home, cx);
    });
    let window = cx.open_window(size(px(width), px(height)), |window, cx| {
        cx.new(|cx| Shell::new(window, cx))
    })?;
    let window = window.into();
    if is_dark {
        cx.update(|cx| cx.set_global(Theme::dark()));
    }
    let wait = |cx: &mut HeadlessAppContext| {
        for _ in 0..6 {
            std::thread::sleep(WAIT / 6);
            // The time of the app stands still without this.
            cx.advance_clock(WAIT / 6);
            cx.run_until_parked();
            // Nothing is asked for before it is drawn.
            let _ = cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx));
        }
    };
    wait(&mut cx);
    for word in words {
        if word == "wait" {
            wait(&mut cx);
        } else if let Some(text) = word.strip_prefix("text:") {
            cx.update_window(window, |_, window, cx| {
                for char in text.chars() {
                    let key = Keystroke {
                        key_char: Some(char.to_string()),
                        ..Keystroke::default()
                    };
                    window.dispatch_keystroke(
                        Keystroke {
                            key: char.to_string(),
                            ..key
                        },
                        cx,
                    );
                }
                anyhow::Ok(())
            })??;
        } else if let Some((x, y)) = word
            .strip_prefix("click:")
            .and_then(|at| at.split_once(','))
        {
            let position = point(px(x.parse()?), px(y.parse()?));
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
            cx.update_window(window, |_, window, cx| {
                let pointed = MouseMoveEvent {
                    position,
                    ..MouseMoveEvent::default()
                };
                window.dispatch_event(PlatformInput::MouseMove(pointed), cx);
                // Some things are there only under the pointer.
                window.draw(cx).clear(cx);
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            })?;
        } else {
            // A name of a key lives as long as the program.
            let key = Keystroke::parse(word.leak())?;
            let released = PlatformInput::KeyUp(KeyUpEvent {
                keystroke: key.clone(),
            });
            cx.update_window(window, |_, window, cx| {
                window.dispatch_keystroke(key, cx);
                window.dispatch_event(released, cx);
            })?;
        }
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))?;
    }
    wait(&mut cx);
    cx.capture_screenshot(window)?.save(&out)?;
    Ok(())
}
