use std::process::ExitCode;

use nook_app::home::{home, own_files};
use nook_app::nook::Nook;
use nook_app::open_at::OpenAt;
use nook_app::screens::connect;
use nook_app::screens::quit::{ask_before_end, quit};
use nook_app::{devices, keys, machines, menu_bar, notices, set_up, settings, updates, window};
use nook_app_model::LocalDaemon;
use nook_app_model::nook_client::update::Version;

fn main() -> ExitCode {
    // The app before an update asks which version took its place.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("nook {}", Version::own());
        return ExitCode::SUCCESS;
    }
    let home = match home() {
        Ok(home) => home,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
    };
    let app = gpui_platform::application();
    app.on_reopen(|cx| window::bring(cx).detach());
    let comes_from = OpenAt::read(std::env::args());
    let (tell, links) = async_channel::unbounded();
    app.on_open_urls(move |urls| {
        for url in urls {
            // The app takes them as long as it runs.
            let _ = tell.try_send(url);
        }
    });
    app.run(move |cx| {
        set_up(cx);
        settings::start(&LocalDaemon::new(&home), &own_files(&home), cx);
        Nook::start(&home, cx);
        machines::start(&home, cx);
        devices::start(&home, cx);
        updates::start(&home, cx);
        cx.on_action(|_: &keys::Quit, cx| quit(cx));
        ask_before_end(cx);
        cx.on_action(|_: &keys::Hide, cx| cx.hide());
        cx.on_action(|_: &keys::HideOthers, cx| cx.hide_other_apps());
        // For the Dock and the menus, if there is no window that hears of it.
        cx.on_action(|_: &keys::NewTask, cx| menu_bar::new_task(cx));
        notices::follow(cx);
        menu_bar::follow(cx);
        // As it was before an update.
        let is_hidden = comes_from.as_ref().is_some_and(|it| it.is_hidden) && menu_bar::keeps(cx);
        if let Some(comes_from) = comes_from {
            if let Some(machine) = comes_from.machine() {
                machines::show(machine, cx);
            }
            cx.set_global(comes_from);
        }
        if !is_hidden {
            window::open(cx).detach();
        }
        cx.spawn(async move |cx| {
            while let Ok(link) = links.recv().await {
                let open = move |window: &mut _, cx: &mut _| connect::open(Some(&link), window, cx);
                cx.update(|cx| window::bring_to(open, cx));
            }
        })
        .detach();
        // Somebody can have gone on in another app while this one started.
        cx.activate(false);
    });
    ExitCode::SUCCESS
}
