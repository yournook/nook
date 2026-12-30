use std::fs;

use nook_test_support::TempHome;

use super::{Memory, is_short};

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
        is_short(self.0.path()).unwrap()
    }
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
    let error = is_short(system.0.path()).unwrap_err();
    assert_eq!(error.to_string(), "/proc/meminfo has no MemAvailable:");
    // A directory in the place of the file cannot be read.
    let system = System::new(32_000, 20_000, "0::/a\n");
    system.write("sys/fs/cgroup/a/memory.max/file", "");
    let error = is_short(system.0.path()).unwrap_err().to_string();
    assert!(error.starts_with("could not read "), "{error}");
}
