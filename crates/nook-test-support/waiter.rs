//! The program that waits as `nook` does until the group of a step is recorded. `build.rs` builds
//! it.

#[path = "../nook-core/src/system/launch/wait.rs"]
mod wait;

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    assert!(args.next().is_some_and(|first| first == wait::NAME));
    wait::run(args)
}
