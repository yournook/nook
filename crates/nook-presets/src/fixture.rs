//! Small projects for the tests of the kinds.

use toml::{Table, Value};

use crate::{Preset, draft};

/// The file of the kind `preset` for a project with `files`, each a name and its content. The
/// `args` of its agent are the commands that the agent may run.
pub(crate) fn file(preset: &str, files: &[(&str, &str)]) -> Table {
    let dir = tempfile::tempdir().unwrap();
    for (name, content) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    let presets = [Preset::named(preset).unwrap()];
    let draft = draft(
        dir.path(),
        &presets,
        |_| false,
        |needs| {
            format!(
                "[[agent]]\nargs = {:?}\nwrite = {:?}\nlocalhost = {}\n",
                needs.commands, needs.write, needs.localhost
            )
        },
    );
    draft.text.parse().expect(&draft.text)
}

/// The commands that the agent may run.
pub(crate) fn allowed(file: &Table) -> Vec<&str> {
    let args = file["agent"][0]["args"].as_array().unwrap().iter();
    args.map(|arg| arg.as_str().unwrap()).collect()
}

/// The directories outside of the worktree that the commands of the agent write to.
pub(crate) fn writes(file: &Table) -> Vec<&str> {
    let write = file["agent"][0]["write"].as_array().unwrap().iter();
    write.map(|dir| dir.as_str().unwrap()).collect()
}

/// Whether the commands of the agent need a server on this machine.
pub(crate) fn needs_localhost(file: &Table) -> bool {
    file["agent"][0]["localhost"].as_bool().unwrap()
}

/// The name and the command of each gate.
pub(crate) fn gates(file: &Table) -> Vec<(&str, &str)> {
    let gates = file.get("gate").and_then(Value::as_array);
    let gates = gates.into_iter().flatten().map(|gate| {
        let name = gate["name"].as_str().unwrap();
        (name, gate["command"].as_str().unwrap())
    });
    gates.collect()
}

pub(crate) fn setup(file: &Table) -> Option<&str> {
    file["worktree"].get("setup")?.as_str()
}
