use std::process::ExitCode;

use gpui::MenuItem;
use nook_app::home::home;
use nook_app::nook::Nook;
use nook_app::screens::quit::quit;
use nook_app::{devices, keys, menu_bar, notices, set_up, window};

fn main() -> ExitCode {
    let home = match home() {
        Ok(home) => home,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
    };
    let app = gpui_platform::application();
    app.on_reopen(|cx| window::bring(cx).detach());
    app.run(move |cx| {
        set_up(cx);
        Nook::start(&home, cx);
        devices::start(&home, cx);
        keys::set_menus(cx);
        cx.set_dock_menu(vec![MenuItem::action("New Task", keys::NewTask)]);
        cx.on_action(|_: &keys::Quit, cx| quit(cx));
        cx.on_action(|_: &keys::Hide, cx| cx.hide());
        cx.on_action(|_: &keys::HideOthers, cx| cx.hide_other_apps());
        // For the Dock and the menus, if there is no window that hears of it.
        cx.on_action(|_: &keys::NewTask, cx| menu_bar::new_task(cx));
        notices::follow(cx);
        menu_bar::follow(cx);
        window::open(cx).detach();
        // Somebody can have gone on in another app while this one started.
        cx.activate(false);
    });
    ExitCode::SUCCESS
}
