//! The side of the computer, to try the app in the simulator: lets devices reach a daemon from this
//! computer only, and prints a new code for each line that it reads. `off` and `on` are the lines that
//! stop it and start it again, as if the network was gone. `hold` and `go` keep back what the daemon
//! answers and let it through again. `look`, `decide`, and `everything` give
//! these rights to every device, and to the codes from then on.
//!
//! `cargo run -p nook-app-ffi --example host -- DIR SOCKET [look|decide|everything]`

use std::error::Error;
use std::io::{self, BufRead as _, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::{fs, thread};

use nook_app_link::{Host, HostSettings, Rights};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, daemon, rest @ ..] = &args[..] else {
        return Err("name a directory for the devices and the socket of a daemon".into());
    };
    let mut rights = rest.first().map_or(Rights::Everything, |name| named(name));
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
    println!("{}", host.make_code(rights)?.link());
    for line in io::stdin().lock().lines() {
        match line?.as_str() {
            "off" => host.stop()?,
            "on" => host.start()?,
            "hold" => gate.close(true),
            "go" => gate.close(false),
            "" => println!("{}", host.make_code(rights)?.link()),
            name => {
                rights = named(name);
                for device in host.devices() {
                    host.set_rights(device.id, rights)?;
                }
            }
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

fn named(name: &str) -> Rights {
    match name {
        "look" => Rights::Look,
        "decide" => Rights::Decide,
        _ => Rights::Everything,
    }
}
