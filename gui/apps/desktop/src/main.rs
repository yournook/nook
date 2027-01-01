use std::process::ExitCode;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, MenuItem, Task, TitlebarOptions, WindowBounds,
    WindowOptions, point, px, size,
};
use nook_app::home::home;
use nook_app::nook::Nook;
use nook_app::shell::Shell;
use nook_app::{devices, keys, notices, set_up};

fn main() -> ExitCode {
    let home = match home() {
        Ok(home) => home,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
    };
    let app = gpui_platform::application();
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open(cx).detach();
        }
    });
    app.run(move |cx| {
        set_up(cx);
        Nook::start(&home, cx);
        devices::start(&home, cx);
        keys::set_menus(cx);
        cx.set_dock_menu(vec![MenuItem::action("New Task", keys::NewTask)]);
        cx.on_action(|_: &keys::Quit, cx| cx.quit());
        cx.on_action(|_: &keys::Hide, cx| cx.hide());
        cx.on_action(|_: &keys::HideOthers, cx| cx.hide_other_apps());
        notices::follow(open, cx);
        open(cx).detach();
        // Somebody can have gone on in another app while this one started.
        cx.activate(false);
    });
    ExitCode::SUCCESS
}

fn open(cx: &mut App) -> Task<Option<AnyWindowHandle>> {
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
            cx.update(|cx| cx.quit());
            None
        }
    })
}
