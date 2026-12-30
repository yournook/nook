//! Makes the programs that tests of every crate run. Cargo builds the programs of a package only for
//! the integration tests of that package.
//!
//! - The one in which a step waits, see `waiter.rs`.
//! - `nook-fakes`. This build script is that program too: Cargo has built it with the library, and it
//!   starts it without arguments.

use std::env::{args_os, current_exe, var_os};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::Command;

fn main() {
    if args_os().len() > 1 {
        nook_fakes::run();
        return;
    }
    for file in ["waiter.rs", "../nook-core/src/system/launch/wait.rs"] {
        println!("cargo::rerun-if-changed={file}");
    }
    let variable = |name| var_os(name).unwrap_or_else(|| panic!("Cargo should set {name}"));
    let out = variable("OUT_DIR");
    let fakes = Path::new(&out).join("nook-fakes");
    let _ = fs::remove_file(&fakes);
    // Not a copy, which macOS would check once more on its first run.
    let this = current_exe().expect("the build script has a path");
    fs::hard_link(this, &fakes).expect("the program should be linked");
    println!("cargo::rustc-env=NOOK_TEST_FAKES={}", fakes.display());

    let program = Path::new(&out).join("waiter");
    let mut rustc = Command::new(variable("RUSTC"));
    rustc
        .args(["--edition=2024", "waiter.rs", "--target"])
        .arg(variable("TARGET"))
        .arg("-o")
        .arg(&program);
    if let Some(linker) = var_os("RUSTC_LINKER") {
        let mut option = OsString::from("-Clinker=");
        option.push(linker);
        rustc.arg(option);
    }
    let status = rustc.status().expect("rustc should run");
    assert!(status.success(), "waiter.rs should build: {status}");
    println!("cargo::rustc-env=NOOK_TEST_WAITER={}", program.display());
}
