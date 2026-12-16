use std::fs::OpenOptions;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;

use nook_platform_experiments::{CHILD_PREFIX, LOCKED};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .expect("usage: lock-holder <file> [--spawn-child]");
    let spawn_child = args.next().as_deref() == Some("--spawn-child");

    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .expect("the lock file should open");
    file.try_lock().expect("the lock should be free");

    let child = spawn_child.then(|| {
        let child = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the child should start");
        println!("{CHILD_PREFIX}{}", child.id());
        child
    });
    println!("{LOCKED}");
    if let Some(mut child) = child {
        let _ = child.wait();
    }
    loop {
        thread::park();
    }
}
