//! The side of the computer, to try the app in the simulator: lets devices reach a daemon from this
//! computer only, and prints a new code for each line that it reads. `off` and `on` are the lines that
//! stop it and start it again, as if the network was gone.
//!
//! `cargo run -p nook-app-ffi --example host -- DIR SOCKET [look|decide|everything]`

use std::error::Error;
use std::io::{self, BufRead as _};
use std::path::PathBuf;

use nook_app_link::{Host, HostSettings, Rights};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, daemon, rest @ ..] = &args[..] else {
        return Err("name a directory for the devices and the socket of a daemon".into());
    };
    let rights = match rest.first().map(String::as_str) {
        Some("look") => Rights::Look,
        Some("decide") => Rights::Decide,
        _ => Rights::Everything,
    };
    let settings = HostSettings {
        dir: PathBuf::from(dir),
        daemon: PathBuf::from(daemon),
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
            _ => println!("{}", host.make_code(rights)?.link()),
        }
    }
    Ok(())
}
