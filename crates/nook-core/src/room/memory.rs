//! Whether the memory of this machine is short.
//!
//! On macOS, only the level "critical" counts. The level "warning" was seen for minutes while
//! normal builds went on without an error, so a machine that builds all day would stand still with
//! it. See section 20 of `docs/platform-behavior.md`.
//!
//! On Linux, memory is short if less than 1 GB is available, or less than a tenth where there is
//! less than 10 GB in all. That is looked at for the whole machine and for each group (cgroup) that
//! Nook is in, because a group can have a limit of its own, and so can each one around it.

#[cfg(any(target_os = "linux", test))]
use std::path::Path;
#[cfg(target_os = "macos")]
use std::process::Command;
#[cfg(any(target_os = "linux", test))]
use std::{fs, io};

use crate::Error;
#[cfg(target_os = "macos")]
use crate::spawn;

/// Whether memory is short now. It must be called where it may block.
///
/// # Errors
///
/// Fails if the system does not say it.
#[cfg(target_os = "macos")]
pub(super) fn is_short() -> Result<bool, Error> {
    let name = "kern.memorystatus_vm_pressure_level";
    let output = spawn::output(Command::new("/usr/sbin/sysctl").args(["-n", name]))
        .map_err(|error| Error::failed("could not run /usr/sbin/sysctl", error))?;
    is_critical(&String::from_utf8_lossy(&output.stdout))
}

/// Whether memory is short now. It must be called where it may block.
///
/// # Errors
///
/// Fails if the system does not say it.
#[cfg(target_os = "linux")]
pub(super) fn is_short() -> Result<bool, Error> {
    is_short_below(Path::new("/"))
}

/// Whether `level` is that of macOS for memory that is as good as used up. 1 is normal, and 2 is a
/// warning.
#[cfg(any(target_os = "macos", test))]
fn is_critical(level: &str) -> Result<bool, Error> {
    let number: Option<u32> = level.trim().parse().ok();
    number
        .map(|level| level >= 4)
        .ok_or_else(|| Error::other(format!("sysctl said {level:?} about the memory")))
}

/// Memory with a limit: that of the machine, or of a group.
#[cfg(any(target_os = "linux", test))]
struct Memory {
    total: u64,
    available: u64,
}

#[cfg(any(target_os = "linux", test))]
impl Memory {
    fn is_short(&self) -> bool {
        self.available < (self.total / 10).min(1_000_000_000)
    }
}

/// The names of the files of a group in one version of cgroup.
#[cfg(any(target_os = "linux", test))]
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

#[cfg(any(target_os = "linux", test))]
const V2: Files = Files {
    root: "sys/fs/cgroup",
    limit: "memory.max",
    used: "memory.current",
    cached: ["inactive_file", "active_file"],
};

#[cfg(any(target_os = "linux", test))]
const V1: Files = Files {
    root: "sys/fs/cgroup/memory",
    limit: "memory.limit_in_bytes",
    used: "memory.usage_in_bytes",
    cached: ["total_inactive_file", "total_active_file"],
};

/// Like [`is_short`], with the files of the system below `root`.
#[cfg(any(target_os = "linux", test))]
fn is_short_below(root: &Path) -> Result<bool, Error> {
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
#[cfg(any(target_os = "linux", test))]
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
#[cfg(any(target_os = "linux", test))]
fn value_of(text: &str, name: &str) -> Option<u64> {
    let mut lines = text.lines().map(str::split_whitespace);
    let mut line = lines.find_map(|mut line| (line.next() == Some(name)).then_some(line))?;
    line.next()?.parse().ok()
}

/// The text of the file at `path`, or `None` if there is none.
#[cfg(any(target_os = "linux", test))]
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
mod tests {
    use std::fs;

    use nook_test_support::TempHome;

    use super::{Memory, is_critical, is_short, is_short_below};

    const MB: u64 = 1_000_000;

    /// The files of a Linux system.
    struct System(TempHome);

    impl System {
        /// A machine with this much memory in MB, whose Nook is in these groups.
        fn new(total: u64, available: u64, groups: &str) -> Self {
            let system = Self(TempHome::new());
            let kilobytes = |mb: u64| mb * MB / 1024 + 1;
            let info = format!(
                "MemTotal:       {} kB\nMemFree:        1 kB\nMemAvailable:   {} kB\n",
                kilobytes(total),
                kilobytes(available)
            );
            system.write("proc/meminfo", &info);
            system.write("proc/self/cgroup", groups);
            system
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// Gives the group at `dir` of version 2 a limit and what it uses, in MB.
        fn limit(&self, dir: &str, max: &str, current: u64, inactive: u64) {
            self.write(&format!("sys/fs/cgroup/{dir}/memory.max"), max);
            let current = (current * MB).to_string();
            self.write(&format!("sys/fs/cgroup/{dir}/memory.current"), &current);
            let stat = format!("anon 5\ninactive_file {}\nfile 7\n", inactive * MB);
            self.write(&format!("sys/fs/cgroup/{dir}/memory.stat"), &stat);
        }

        fn is_short(&self) -> bool {
            is_short_below(self.0.path()).unwrap()
        }
    }

    #[test]
    fn this_machine_says_whether_its_memory_is_short() {
        is_short().unwrap();
    }

    #[test]
    fn on_macos_a_warning_is_not_yet_short() {
        for (level, short) in [("1\n", false), ("2\n", false), ("4\n", true)] {
            assert_eq!(is_critical(level).unwrap(), short, "{level}");
        }
        assert_eq!(
            is_critical("").unwrap_err().to_string(),
            "sysctl said \"\" about the memory"
        );
    }

    #[test]
    fn memory_is_short_below_1_gb_or_a_tenth_of_a_small_machine() {
        for (total, available, short) in [
            (32_000, 1_001, false),
            (32_000, 999, true),
            (4_000, 401, false),
            (4_000, 399, true),
        ] {
            let system = System::new(total, available, "");
            assert_eq!(system.is_short(), short, "{available} of {total}");
        }
        let is_short = |total, available| Memory { total, available }.is_short();
        assert_eq!((is_short(4_000, 400), is_short(4_000, 399)), (false, true));
    }

    #[test]
    fn a_group_and_each_one_around_it_can_have_less_left_than_the_machine() {
        let system = System::new(32_000, 20_000, "0::/a/b\n");
        assert!(!system.is_short(), "without any limit");
        system.limit("a/b", "max\n", 9_000, 0);
        assert!(!system.is_short(), "a group without a limit");
        system.limit("a/b", "4000000000\n", 3_700, 0);
        assert!(system.is_short(), "300 MB are left");
        // The system takes back what is only cached.
        system.limit("a/b", "4000000000\n", 3_700, 200);
        assert!(!system.is_short(), "500 MB are left");
        system.limit("a", "4000000000\n", 3_900, 0);
        assert!(system.is_short(), "100 MB are left in the group around it");
        system.limit("a", "max\n", 3_900, 0);
        system.limit("", "4000000000\n", 3_900, 0);
        assert!(system.is_short(), "100 MB are left at the top");
    }

    #[test]
    fn files_that_were_read_again_and_again_are_only_cached_too() {
        // As on a machine that builds all day: almost all of it is files.
        let system = System::new(32_000, 20_000, "0::/a\n5:memory:/a\n");
        let (limit, used) = ("4000000000\n", "3900000000\n");
        let check = |dir: &str, names: [&str; 3], active: &str, inactive: &str| {
            let [max, current, stat] = names.map(|name| format!("sys/fs/cgroup/{dir}/{name}"));
            system.write(&max, limit);
            system.write(&current, used);
            let line = |name: &str, mb: u64| format!("{name} {}\n", mb * MB);
            for (many, few, short) in [(3_000, 100, false), (200, 100, false), (100, 100, true)] {
                let text = line("anon", 500) + &line(inactive, few) + &line(active, many);
                system.write(&stat, &text);
                assert_eq!(system.is_short(), short, "{active} {many}");
            }
            system.write(&max, "max\n");
        };
        let v2 = ["memory.max", "memory.current", "memory.stat"];
        check("a", v2, "active_file", "inactive_file");
        let v1 = [
            "memory.limit_in_bytes",
            "memory.usage_in_bytes",
            "memory.stat",
        ];
        check("memory/a", v1, "total_active_file", "total_inactive_file");
    }

    #[test]
    fn a_container_that_sees_the_path_of_the_machine_has_its_limit_at_the_top() {
        let system = System::new(32_000, 20_000, "0::/docker/1f\n");
        system.limit("", "256000000\n", 250, 0);
        assert!(system.is_short());
        system.limit("", "256000000\n", 250, 247);
        assert!(!system.is_short());
    }

    #[test]
    fn version_1_has_other_names_and_only_the_group_for_the_memory_counts() {
        let groups = "7:cpuset:/other\n5:cpu,memory:/docker/1f\nnonsense\n";
        let system = System::new(32_000, 20_000, groups);
        let write = |dir: &str, limit: &str, inactive: u64| {
            let at = |name: &str| format!("sys/fs/cgroup/memory/{dir}/{name}");
            system.write(&at("memory.limit_in_bytes"), limit);
            system.write(&at("memory.usage_in_bytes"), "3900000000\n");
            let stat = format!("inactive_file 0\ntotal_inactive_file {inactive}\n");
            system.write(&at("memory.stat"), &stat);
        };
        write("other", "4000000000\n", 0);
        write("docker/1f", "9223372036854771712\n", 0);
        assert!(!system.is_short(), "without a limit");
        write("docker/1f", "4000000000\n", 0);
        assert!(system.is_short());
        write("docker/1f", "4000000000\n", 1_000_000_000);
        assert!(!system.is_short());
    }

    #[test]
    fn a_system_that_does_not_say_it_is_an_error() {
        let system = System::new(32_000, 20_000, "");
        system.write("proc/meminfo", "MemTotal: 32000000 kB\n");
        let error = is_short_below(system.0.path()).unwrap_err();
        assert_eq!(error.to_string(), "/proc/meminfo has no MemAvailable:");
        // A directory in the place of the file cannot be read.
        let system = System::new(32_000, 20_000, "0::/a\n");
        system.write("sys/fs/cgroup/a/memory.max/file", "");
        let error = is_short_below(system.0.path()).unwrap_err().to_string();
        assert!(error.starts_with("could not read "), "{error}");
    }
}
