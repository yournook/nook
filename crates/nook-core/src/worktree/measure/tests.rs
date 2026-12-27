use std::fs::{self, File, Permissions};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::time::SystemTime;

use nook_test_support::TempHome;

use super::*;
use crate::delete::remove_all;
use crate::descent::tests::make_deep;

const BIG: usize = 300_000;

/// The directory `tree` in a home of its own.
struct Tree(TempHome);

impl Tree {
    /// With `src/code` and `out/deep/built`.
    fn new() -> Self {
        let tree = Self(TempHome::new());
        tree.write("src/code", 20_000);
        tree.write("out/deep/built", BIG);
        tree
    }

    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join("tree").join(path)
    }

    fn write(&self, path: &str, bytes: usize) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7; bytes]).unwrap();
    }

    /// What the system says that these take.
    fn blocks(&self, paths: &[&str]) -> u64 {
        let found = paths
            .iter()
            .map(|path| fs::symlink_metadata(self.path(path)).unwrap());
        found.map(|found| found.blocks() * 512).sum()
    }

    fn measure(&self, outputs: &[&str]) -> Measured {
        self.measure_while(outputs, &mut || true).unwrap()
    }

    /// Asks `go_on` at each step.
    fn measure_while(&self, outputs: &[&str], go_on: &mut dyn FnMut() -> bool) -> Option<Measured> {
        self.measure_in_bursts(outputs, Duration::ZERO, go_on)
    }

    fn measure_in_bursts(
        &self,
        outputs: &[&str],
        burst: Duration,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Option<Measured> {
        let outputs: Vec<_> = outputs.iter().map(PathBuf::from).collect();
        measure(&self.path(""), &outputs, &mut Pace::new(burst, go_on))
    }
}

fn sum(bytes: u64, is_complete: bool) -> Sum {
    Sum { bytes, is_complete }
}

const ALL: [&str; 6] = ["", "src", "src/code", "out", "out/deep", "out/deep/built"];

#[test]
fn a_worktree_takes_what_its_files_take_with_and_without_output() {
    let tree = Tree::new();
    let measured = tree.measure(&["out", "none"]);
    assert_eq!(measured.all, sum(tree.blocks(&ALL), true));
    assert_eq!(measured.output, sum(tree.blocks(&ALL[3..]), true));
    assert!(measured.output.bytes >= BIG as u64, "{measured:?}");

    // One in another one counts once.
    assert_eq!(tree.measure(&["out", "out/deep"]), measured);
    assert_eq!(tree.measure(&[]).all, measured.all);
    assert_eq!(tree.measure(&[]).output, NOTHING);

    fs::remove_dir_all(tree.path("out")).unwrap();
    let measured = tree.measure(&["out"]);
    assert_eq!(measured.all, sum(tree.blocks(&ALL[..3]), true));
    assert_eq!(measured.output, NOTHING);
}

#[test]
fn a_file_with_a_hole_takes_less_than_its_length() {
    let tree = Tree::new();
    let before = tree.measure(&[]).all.bytes;
    let length = 1 << 30;
    let file = File::create(tree.path("src/hole")).unwrap();
    file.set_len(length).unwrap();
    let measured = tree.measure(&[]).all;
    assert!(measured.bytes - before < length / 2, "{measured:?}");
}

#[test]
fn a_file_is_early_if_it_has_changed_just_now_and_takes_less_than_its_length() {
    let now = Duration::from_hours(500_000);
    let changed = |ago: u64| now.checked_sub(Duration::from_secs(ago)).unwrap();
    for (length, bytes, changed, expected) in [
        // ZFS says this of each new file.
        (BIG as u64, 512, changed(0), true),
        (BIG as u64, 0, changed(59), true),
        (BIG as u64, 0, changed(60), false),
        (BIG as u64, 0, Duration::ZERO, false),
        // Only a part is written yet.
        (4097, 4096, changed(1), true),
        (4096, 4096, changed(1), false),
        (1, 4096, changed(1), false),
        (0, 0, changed(1), false),
        // It changed while Nook measured, or the clock was set back.
        (1, 0, now + Duration::from_hours(1), true),
    ] {
        let is_early = is_early(length, bytes, changed, now);
        assert_eq!(is_early, expected, "{length} {bytes} {changed:?}");
    }
}

/// A file with a hole that was just written looks like one without its blocks.
#[test]
fn a_number_with_a_file_that_may_lack_blocks_is_not_complete() {
    let tree = Tree::new();
    // Its text is longer than what it takes.
    symlink("x".repeat(50), tree.path("src/link")).unwrap();
    let is_known = || {
        let measured = tree.measure(&["out"]);
        let [all, output] = [measured.all, measured.output].map(|sum| sum.is_complete);
        (all, output, measured.is_early)
    };
    assert_eq!(is_known(), (true, true, false));
    let hole = |path: &str| {
        let file = File::create(tree.path(path)).unwrap();
        file.set_len(1 << 30).unwrap();
    };
    hole("src/hole");
    assert_eq!(is_known(), (false, true, true));

    // With several names, it is output only if all are.
    fs::hard_link(tree.path("src/hole"), tree.path("out/hole")).unwrap();
    assert_eq!(is_known(), (false, true, true));
    fs::rename(tree.path("src/hole"), tree.path("out/again")).unwrap();
    assert_eq!(is_known(), (false, false, true));
    for name in ["out/again", "out/hole"] {
        fs::remove_file(tree.path(name)).unwrap();
    }
    hole("out/hole");
    assert_eq!(is_known(), (false, false, true));

    // Something else that is not known is not worth another look so soon.
    fs::remove_file(tree.path("out/hole")).unwrap();
    make_deep(&tree.path("src"));
    assert_eq!(is_known(), (false, true, false));
    remove_all(&tree.path("src")).unwrap();
}

#[test]
fn a_file_with_several_names_counts_once_and_goes_only_with_all_of_them() {
    let tree = Tree::new();
    let link = |from: &str, to: &str| fs::hard_link(tree.path(from), tree.path(to)).unwrap();
    link("out/deep/built", "out/again");
    let all = tree.measure(&["out"]);
    assert_eq!(all.all.bytes, tree.blocks(&ALL));
    assert_eq!(all.output.bytes, tree.blocks(&ALL[3..]));

    link("out/deep/built", "src/kept");
    let measured = tree.measure(&["out"]);
    assert_eq!(measured.all.bytes, tree.blocks(&ALL));
    assert_eq!(measured.output.bytes, tree.blocks(&["out", "out/deep"]));
    assert!(measured.shared.files.is_empty(), "all names are here");

    // It stays for whoever has the name outside, too.
    fs::rename(tree.path("src/kept"), tree.0.path().join("outside")).unwrap();
    let outside = tree.measure(&["out"]);
    assert_eq!(
        (outside.all, outside.output),
        (measured.all, measured.output)
    );
    let built = fs::metadata(tree.path("out/deep/built")).unwrap();
    let shared = Shared {
        device: i128::from(built.dev()),
        files: vec![(built.ino(), built.blocks() * 512)],
    };
    assert_eq!(outside.shared, shared);
}

#[test]
fn a_link_is_not_followed() {
    let tree = Tree::new();
    let mine = tree.0.path().join("mine");
    fs::create_dir(&mine).unwrap();
    fs::write(mine.join("big"), vec![7; BIG]).unwrap();
    symlink(&mine, tree.path("src/dir")).unwrap();
    symlink(mine.join("big"), tree.path("src/file")).unwrap();
    let mut all = ALL.to_vec();
    all.extend(["src/dir", "src/file"]);
    assert_eq!(tree.measure(&[]).all, sum(tree.blocks(&all), true));

    let link = tree.0.path().join("link");
    symlink(tree.path(""), &link).unwrap();
    assert_eq!(
        measure(&link, &[], &mut Pace::new(BURST, &mut || true)),
        None
    );
}

#[test]
fn what_cannot_be_read_is_said_to_be_missing() {
    let tree = Tree::new();
    let set = |path: &str, mode| {
        fs::set_permissions(tree.path(path), Permissions::from_mode(mode)).unwrap();
    };
    set("src", 0o000);
    if fs::read_dir(tree.path("src")).is_ok() {
        // Root can read everything.
        return;
    }
    let measured = tree.measure(&["out"]);
    set("src", 0o700);
    assert!(!measured.all.is_complete);
    assert_eq!(measured.output, sum(tree.blocks(&ALL[3..]), true));

    // The names can be read, but not what they are.
    set("out/deep", 0o400);
    let measured = tree.measure(&["out"]);
    set("out/deep", 0o700);
    assert!(!measured.all.is_complete);
    assert!(!measured.output.is_complete);
}

#[test]
fn a_directory_that_is_too_deep_is_said_to_be_missing() {
    let tree = Tree::new();
    fs::create_dir_all(tree.path(&["d"; 200].join("/"))).unwrap();
    assert!(tree.measure(&[]).all.is_complete);

    make_deep(&tree.path("out/deep"));
    let measured = tree.measure(&["out"]);
    assert!(!measured.all.is_complete);
    assert!(!measured.output.is_complete);
    remove_all(&tree.path("")).unwrap();
}

#[test]
fn a_path_is_too_long_from_one_length_on() {
    let tree = Tree::new();
    let root = open(tree.path(""), NO_LINK, Mode::empty()).unwrap();
    let stat = fstat(&root).unwrap();
    for (length, fits) in [(LONGEST_PATH - 2, true), (LONGEST_PATH - 1, false)] {
        for is_output in [false, true] {
            let mut tally = Tally::new(&stat, &[]);
            let of = tally.add_folder("d".repeat(length).into(), &stat, is_output);
            let place = tally.look_at_folder(of, c"d", &stat);
            assert_eq!(place, fits.then_some(of + 1));
            assert_eq!(tally.measured.all.is_complete, fits);
            assert_eq!(tally.measured.output.is_complete, fits || !is_output);
        }
    }
}

/// Whatever changes at whatever time, a sum that is wrong says so.
#[test]
fn what_moves_meanwhile_is_not_silently_left_out() {
    let mut were_wrong = 0;
    for (from, to) in [("a", "b"), ("b", "a")] {
        for step in 0.. {
            let tree = Tree(TempHome::new());
            tree.write("a/x", 10);
            tree.write("b/x", 10);
            tree.write(&format!("{from}/big"), BIG);
            for dir in ["a", "b", ""] {
                // Some file systems do not tell two changes within some milliseconds apart.
                let dir = File::open(tree.path(dir)).unwrap();
                dir.set_modified(SystemTime::UNIX_EPOCH).unwrap();
            }
            let full = tree.measure(&["a", "b"]);
            let mut steps = 0;
            let measured = tree.measure_while(&["a", "b"], &mut || {
                if steps == step {
                    let to = tree.path(&format!("{to}/big"));
                    fs::rename(tree.path(&format!("{from}/big")), to).unwrap();
                }
                steps += 1;
                true
            });
            if steps <= step {
                break;
            }
            let measured = measured.unwrap();
            if measured.all.bytes != full.all.bytes {
                assert!(!measured.all.is_complete, "{from} at {step}: {measured:?}");
                assert!(
                    !measured.output.is_complete,
                    "{from} at {step}: {measured:?}"
                );
                were_wrong += 1;
            }
        }
    }
    assert!(were_wrong > 0);
}

#[test]
fn a_worktree_that_goes_meanwhile_gives_no_whole_number() {
    let tree = Tree::new();
    let mut is_there = true;
    let measured = tree.measure_while(&[], &mut || {
        if is_there {
            fs::rename(tree.path(""), tree.0.path().join("away")).unwrap();
            is_there = false;
        }
        true
    });
    assert!(!measured.unwrap().all.is_complete);
    assert!(tree.measure_while(&[], &mut || true).is_none());
}

#[test]
fn it_ends_as_soon_as_it_may_not_go_on() {
    let tree = Tree::new();
    let mut all = 0;
    tree.measure_while(&[], &mut || {
        all += 1;
        true
    });
    // Each entry, each directory at the end, and the end.
    assert_eq!(all, 5 + 4 + 1);
    for last in 0..all {
        let mut asked = 0;
        let measured = tree.measure_while(&[], &mut || {
            asked += 1;
            asked <= last
        });
        assert_eq!((measured, asked), (None, last + 1));
    }
}

#[test]
fn it_asks_only_after_a_burst_and_rests_four_times_as_long() {
    let tree = Tree::new();
    let mut asked = 0;
    let an_hour = Duration::from_hours(1);
    let measured = tree.measure_in_bursts(&[], an_hour, &mut || {
        asked += 1;
        true
    });
    assert!(measured.is_some());
    assert_eq!(asked, 1);

    let ms = Duration::from_millis;
    assert_eq!(rest_after(ms(5)), ms(20));
    assert_eq!(rest_after(ms(60_000)), ms(1000));
}

#[test]
fn what_has_ended_once_does_not_go_on() {
    let mut asked = 0;
    let mut go_on = || {
        asked += 1;
        asked > 1
    };
    let mut pace = Pace::new(Duration::ZERO, &mut go_on);
    assert!(pace.step().is_break());
    // Also within a burst, and if it were asked again.
    pace.burst = Duration::from_hours(1);
    assert!(pace.step().is_break());
    assert!(pace.ask().is_break());
}

/// Prints how long a large worktree takes, with rests and without. `docs/platform-behavior.md` has
/// the numbers.
#[test]
#[ignore = "it makes 100,000 files and only prints"]
fn how_long_100_000_files_take() {
    let tree = Tree(TempHome::new());
    for file in 0..100_000 {
        tree.write(&format!("out/{}/{file}", file / 100), 10);
    }
    for (what, burst) in [("without rests", Duration::MAX), ("with rests", BURST)] {
        let since = Instant::now();
        let measured = tree.measure_in_bursts(&["out"], burst, &mut || true);
        println!("{what}: {:?}, {measured:?}", since.elapsed());
    }
}

#[test]
fn another_file_system_is_not_entered_and_a_subvolume_is_said_to_be_missing() {
    let tree = Tree::new();
    let root = open(tree.path(""), NO_LINK, Mode::empty()).unwrap();
    let mut tally = Tally::new(&fstat(&root).unwrap(), &[]);
    let entry = |name| Seen::Entry {
        parent: &root,
        name,
    };
    assert_eq!(tally.look(0, &entry(c"src")), Some(1));
    let before = tally.measured.clone();
    tally.device += 1;
    assert_eq!(tally.look(0, &entry(c"out")), None);
    assert_eq!(tally.measured, before);

    let mut out = statat(&root, c"out", AtFlags::SYMLINK_NOFOLLOW).unwrap();
    out.st_ino = SUBVOLUME;
    assert_eq!(tally.look_at_folder(0, c"out", &out), None);
    let mut missing = before;
    missing.all.is_complete = false;
    assert_eq!(tally.measured, missing);
}
