//! A script that runs hooks as Claude Code does.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent::{quote, write_executable};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/claude.pl");

/// A fake Claude Code. It runs the hooks of its last `--settings`, unless `disableAllHooks` is
/// in there: `SessionStart`, and for each of its calls `PreToolUse` and, if that blocked
/// nothing, `PostToolUse` or `PostToolUseFailure`. The calls are `call-1`, `call-2`, and so
/// on. It runs the command of a `Bash` that no hook blocks, and nothing else.
#[derive(Debug)]
pub struct FakeClaude {
    dir: PathBuf,
}

impl FakeClaude {
    /// Writes the script into `dir`, which is created.
    ///
    /// # Panics
    ///
    /// Panics if that fails.
    #[must_use]
    pub fn write_to(dir: &Path) -> Self {
        fs::create_dir_all(dir).expect("the directory should be created");
        let claude = Self {
            dir: dir.to_owned(),
        };
        let text = format!(
            "#!/bin/sh\nexec perl {} {} \"$@\"\n",
            quote(SCRIPT),
            quote(&dir.to_string_lossy())
        );
        write_executable(&claude.path(), &text);
        claude
    }

    /// The executable.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.dir.join("claude.sh")
    }

    /// Makes the next run call these tools with these inputs, and forgets the last one.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn will_call(&self, calls: &[(&str, Value)]) {
        let _ = fs::remove_file(self.dir.join("results.json"));
        let calls = serde_json::to_string(calls).expect("the calls are JSON");
        fs::write(self.dir.join("calls.json"), calls).expect("the calls should be written");
    }

    /// Each call of the last run, with what the agent was told if a hook blocked it. An error
    /// if no run has got to its end since [`FakeClaude::will_call`].
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read.
    ///
    /// # Panics
    ///
    /// Panics if the file is not what the script writes.
    pub fn results(&self) -> std::io::Result<Vec<(String, Option<String>)>> {
        let results = fs::read(self.dir.join("results.json"))?;
        Ok(serde_json::from_slice(&results).expect("the results are JSON"))
    }
}
