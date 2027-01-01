//! The side of the computer, to try the app in the simulator: lets devices reach a daemon from this
//! computer only, and prints a new code for each line that it reads. `off` and `on` are the lines that
//! stop it and start it again, as if the network was gone. `look`, `decide`, and `everything` give
//! these rights to every device, and to the codes from then on.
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
    let mut rights = rest.first().map_or(Rights::Everything, |name| named(name));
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

fn named(name: &str) -> Rights {
    match name {
        "look" => Rights::Look,
        "decide" => Rights::Decide,
        _ => Rights::Everything,
    }
}
