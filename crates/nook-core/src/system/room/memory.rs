//! Whether the memory of a machine with Linux is short. For macOS, see [`super::macos`].
//!
//! It is short if less than 1 GB is available, or less than a tenth where there is
//! less than 10 GB in all. That is looked at for the whole machine and for each group (cgroup) that
//! Nook is in, because a group can have a limit of its own, and so can each one around it.

use std::path::Path;
use std::{fs, io};

use crate::Error;

/// Memory with a limit: that of the machine, or of a group.
struct Memory {
    total: u64,
    available: u64,
}

impl Memory {
    fn is_short(&self) -> bool {
        self.available < (self.total / 10).min(1_000_000_000)
    }
}

/// The names of the files of a group in one version of cgroup.
struct Files {
    /// Where the groups are.
    root: &'static str,
    limit: &'static str,
    used: &'static str,
    /// The lines of `memory.stat` with the memory of files that are only cached, which the system
    /// takes back when it needs it. The files that were read more than once are the active ones. It
    /// takes those back too, only later, and a build reads most of its files again and again.
    cached: [&'static str; 2],
}

const V2: Files = Files {
    root: "sys/fs/cgroup",
    limit: "memory.max",
    used: "memory.current",
    cached: ["inactive_file", "active_file"],
};

const V1: Files = Files {
    root: "sys/fs/cgroup/memory",
    limit: "memory.limit_in_bytes",
    used: "memory.usage_in_bytes",
    cached: ["total_inactive_file", "total_active_file"],
};

/// Whether memory is short now, as the files of the system below `root` say. It must be called
/// where it may block.
///
/// # Errors
///
/// Fails if they do not say it.
pub(super) fn is_short(root: &Path) -> Result<bool, Error> {
    let info = root.join("proc/meminfo");
    let info = read(&info)?.unwrap_or_default();
    let of_machine = |name| {
        let kilobytes = value_of(&info, name)
            .ok_or_else(|| Error::other(format!("/proc/meminfo has no {name}")))?;
        Ok::<_, Error>(kilobytes.saturating_mul(1024))
    };
    let machine = Memory {
        total: of_machine("MemTotal:")?,
        available: of_machine("MemAvailable:")?,
    };
    if machine.is_short() {
        return Ok(true);
    }
    // There is none on a system without groups.
    let groups = read(&root.join("proc/self/cgroup"))?.unwrap_or_default();
    for line in groups.lines() {
        // Such as `0::/user.slice` in version 2, and `5:cpu,memory:/docker/1f` in version 1.
        let mut fields = line.splitn(3, ':').skip(1);
        let (Some(controllers), Some(path)) = (fields.next(), fields.next()) else {
            continue;
        };
        let files = match controllers {
            "" => V2,
            _ if controllers.split(',').any(|name| name == "memory") => V1,
            _ => continue,
        };
        let top = root.join(files.root);
        // In a container, the path can be that of the machine, which is not there. The limit of the
        // container is then at the top.
        let group = top.join(path.trim_start_matches('/'));
        for dir in group.ancestors().take_while(|dir| dir.starts_with(&top)) {
            if group_memory(dir, &files)?.is_some_and(|memory| memory.is_short()) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The memory of the group at `dir`, or `None` if it has no limit.
fn group_memory(dir: &Path, files: &Files) -> Result<Option<Memory>, Error> {
    let number =
        |name| Ok::<_, Error>(read(&dir.join(name))?.and_then(|it| it.trim().parse().ok()));
    // Version 2 says `max` if there is no limit. Version 1 says a number that no machine has.
    let (Some(total), Some(used)) = (number(files.limit)?, number(files.used)?) else {
        return Ok(None);
    };
    let stat = read(&dir.join("memory.stat"))?.unwrap_or_default();
    let cached = files.cached.map(|name| value_of(&stat, name).unwrap_or(0));
    let used = cached.into_iter().fold(used, u64::saturating_sub);
    Ok(Some(Memory {
        total,
        available: total.saturating_sub(used),
    }))
}

/// The number after `name` in a file with one name and its value on each line.
fn value_of(text: &str, name: &str) -> Option<u64> {
    let mut lines = text.lines().map(str::split_whitespace);
    let mut line = lines.find_map(|mut line| (line.next() == Some(name)).then_some(line))?;
    line.next()?.parse().ok()
}

/// The text of the file at `path`, or `None` if there is none.
fn read(path: &Path) -> Result<Option<String>, Error> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            let what = format!("could not read {}", path.display());
            Err(Error::failed(what, error))
        }
    }
}

#[cfg(test)]
mod tests;
