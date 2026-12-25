# Rust

If the top directory of a repository has a `Cargo.toml`, `nook init` writes a `nook.toml` for Rust. `nook init --preset rust` does so without asking.

## Setup and gates

There is no setup. The gates download what they need, and all worktrees use the Cargo home of your user. Each worktree has its own `target` directory, so the first build in it takes longer. `reclaim` has `target`, so Nook [removes it](../security-model.md#what-nook-protects) from the worktree of a task that nobody has gone on with for a while. The next run builds it again.

The agent runs in [a sandbox](../terminal-ui/agents.md#the-sandbox), whose commands cannot write in your home folder. Cargo writes there only what it downloads.

- If the agent adds a dependency that is not on your machine yet, Cargo cannot download it in the sandbox.
- If your tests start a server, set `sandbox_localhost = true`. Otherwise they fail when the agent runs them.

| Gate | Command |
|---|---|
| `fmt` | `cargo fmt --all --check` |
| `clippy` | `cargo clippy --workspace --all-targets -- -D warnings` |
| `test` | `cargo test --workspace` |

- The gates `fmt` and `clippy` look at the whole workspace, so the project has to pass both before the first task.
- A gate for mutation testing with [cargo-mutants](https://mutants.rs) is in the file as a comment. It changes the code of the task and tells whether a test notices. To use it, install cargo-mutants and remove the `#` signs.

## Files that need a person

| Files | Rule |
|---|---|
| Everything in `.cargo`, `clippy.toml`, `rustfmt.toml`, and `rust-toolchain.toml` | Protected |
| `*.snap`, the snapshots of insta | Protected, but a task may add new ones |
| `Cargo.toml`, `Cargo.lock`, and the settings of CI | High risk |

The test files are not protected, because Nook compares the tests in them. A task that [weakens a test](../security-model.md#what-nook-protects) needs a person, and one that only adds or renames tests does not. [What this does not see](../security-model.md#what-nook-does-not-protect-against) is listed under weak tests.
