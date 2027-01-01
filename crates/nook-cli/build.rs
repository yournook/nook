//! Makes `NOOK_SAYS_VERSION`, what `nook --version` says. A build that is no release adds its
//! commit, so that nobody takes it for one.

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=NOOK_RELEASE");
    let version = env!("CARGO_PKG_VERSION");
    let is_release = std::env::var_os("NOOK_RELEASE").is_some();
    let says = if is_release {
        version.to_owned()
    } else {
        // Each commit and each checkout adds a line to it.
        let log = git(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "logs/HEAD",
        ]);
        if let Some(log) = log.filter(|log| Path::new(log).exists()) {
            println!("cargo::rerun-if-changed={log}");
        }
        let commit = git(&["rev-parse", "--short=12", "HEAD"]);
        let commit = commit.as_deref().unwrap_or("an unknown commit");
        format!("{version} (build for developers, {commit})")
    };
    println!("cargo::rustc-env=NOOK_SAYS_VERSION={says}");
}

/// `None` without Git or outside of a repository, as in an archive of the code.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    let said = String::from_utf8(output.stdout).ok()?;
    { output.status.success() }.then(|| said.trim().to_owned())
}
