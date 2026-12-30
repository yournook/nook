//! Builds the program in which a step waits, see `waiter.rs`. The unit tests of `nook-core` need
//! one, and Cargo builds the programs of a package only for its integration tests.

use std::env::var_os;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

fn main() {
    for file in ["waiter.rs", "../nook-core/src/system/launch/wait.rs"] {
        println!("cargo::rerun-if-changed={file}");
    }
    let variable = |name| var_os(name).unwrap_or_else(|| panic!("Cargo should set {name}"));
    let program = Path::new(&variable("OUT_DIR")).join("waiter");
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
