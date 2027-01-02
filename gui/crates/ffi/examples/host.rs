//! The side of the computer, to try the app in the simulator: lets devices reach a daemon from this
//! computer only, and prints a new code for each line that it reads. `off` and `on` are the lines that
//! stop it and start it again, as if the network was gone. `hold` and `go` keep back what the daemon
//! answers and let it through again. `chosen TEXT` is as if the person had chosen in the app what is in
//! the `TEXT` for `ui.toml`, such as `screen = { language = "ja" }`.
//!
//! `cargo run -p nook-app-ffi --example host -- DIR SOCKET`

use std::error::Error;
use std::io::{self, BufRead as _, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::{fs, thread};

use nook_app_link::{Chosen, Host, HostSettings};
use nook_app_model::nook_client::ui_settings::{InUse, Interface, Look};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, daemon] = &args[..] else {
        return Err("name a directory for the devices and the socket of a daemon".into());
    };
    let dir = PathBuf::from(dir);
    fs::create_dir_all(&dir)?;
    let between = dir.join("between.sock");
    let gate = Arc::new(Gate::default());
    pass_on(&between, PathBuf::from(daemon), Arc::clone(&gate))?;
    let settings = HostSettings {
        dir,
        daemon: between,
        name: "Studio".to_owned(),
        only_this_computer: true,
    };
    let host = Host::open(settings, || {})?;
    host.start()?;
    println!("{:?}", host.state());
    println!("{}", host.make_code()?.link());
    for line in io::stdin().lock().lines() {
        let line = line?;
        if let Some(text) = line.strip_prefix("chosen ") {
            let app = InUse::begin(&Look::Text(text.to_owned()), Interface::App).0;
            host.tell(Chosen::of(&app));
            continue;
        }
        match line.as_str() {
            "off" => host.stop()?,
            "on" => host.start()?,
            "hold" => gate.close(true),
            "go" => gate.close(false),
            _ => println!("{}", host.make_code()?.link()),
        }
    }
    Ok(())
}

/// Whether the answers of the daemon are kept back.
#[derive(Default)]
struct Gate {
    is_closed: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn close(&self, is_closed: bool) {
        *self.is_closed.lock().unwrap() = is_closed;
        self.changed.notify_all();
    }

    fn pass(&self) {
        let is_closed = self.is_closed.lock().unwrap();
        drop(self.changed.wait_while(is_closed, |it| *it).unwrap());
    }
}

/// Connects what comes to the socket `between` with the `daemon`, through the gate.
fn pass_on(between: &Path, daemon: PathBuf, gate: Arc<Gate>) -> io::Result<()> {
    let _ = fs::remove_file(between);
    let listener = UnixListener::bind(between)?;
    thread::spawn(move || {
        for app in listener.incoming().flatten() {
            let Ok(daemon) = UnixStream::connect(&daemon) else {
                continue;
            };
            let (Ok(from_app), Ok(to_daemon)) = (app.try_clone(), daemon.try_clone()) else {
                continue;
            };
            let gate = Arc::clone(&gate);
            thread::spawn(move || copy(from_app, to_daemon, || {}));
            thread::spawn(move || copy(daemon, app, || gate.pass()));
        }
    });
    Ok(())
}

fn copy(mut from: UnixStream, mut to: UnixStream, before: impl Fn()) {
    let mut bytes = vec![0; 64 * 1024];
    while let Ok(count @ 1..) = from.read(&mut bytes) {
        before();
        if to.write_all(&bytes[..count]).is_err() {
            break;
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}
