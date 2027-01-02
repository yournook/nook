//! The window, of which there is one at most. The person can close it while nook stays in the menu
//! bar.

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Task, TitlebarOptions, Window, WindowBounds,
    WindowOptions, point, px, size,
};

use crate::screens::quit::{end, quit, would_lose_text};
use crate::shell::Shell;
use crate::{mac, menu_bar, shell};

pub fn open(cx: &mut App) -> Task<Option<AnyWindowHandle>> {
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(900.), px(560.))),
        titlebar: Some(TitlebarOptions {
            title: Some("nook".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(20.))),
        }),
        ..WindowOptions::default()
    };
    let opened = cx.open_window(options, |window, cx| cx.new(|cx| Shell::new(window, cx)));
    cx.spawn(async move |cx| match opened.await {
        Ok(window) => Some(window.into()),
        Err(error) => {
            eprintln!("The window does not open: {error:#}");
            // Nothing could be asked without it.
            cx.update(end);
            None
        }
    })
}

/// Shows the window in front of everything else, wherever it was.
pub fn bring(cx: &mut App) -> Task<Option<AnyWindowHandle>> {
    mac::keep(cx);
    let window = match cx.windows().first().copied() {
        Some(window) => {
            // It can be closed by now.
            let _ = window.update(cx, |_, window, _| window.activate_window());
            Task::ready(Some(window))
        }
        None => open(cx),
    };
    cx.activate(true);
    window
}

/// As [`bring`], and then does this in it.
pub fn bring_to(then: impl FnOnce(&mut Window, &mut App) + 'static, cx: &mut App) {
    let window = bring(cx);
    cx.spawn(async move |cx| {
        if let Some(window) = window.await {
            // It can be closed by now.
            let _ = window.update(cx, |_, window, cx| then(window, cx));
        }
    })
    .detach();
}

/// As its red button does.
pub fn close(window: &mut Window, cx: &mut App) {
    if leave(window, cx) {
        window.remove_window();
    }
}

/// Returns whether the window ends. Otherwise it is only away, with everything that the person wrote
/// in it.
pub(crate) fn leave(window: &mut Window, cx: &mut App) -> bool {
    if !menu_bar::keeps(cx) {
        // The app ends with it.
        let ends = !would_lose_text(cx);
        if !ends {
            quit(cx);
        }
        return ends;
    }
    shell::with(window, cx, Shell::leave_screen);
    mac::hide(window, cx);
    false
}
