use std::fs;
use std::future::{pending, ready};
use std::io;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use nook_test_support::{TempHome, wait_until};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use super::{
    Disk, LOOK_AGAIN, Machine, Measure, Place, Room, ShortDisk, Told, free_of, in_home, stat,
    wait_for_memory,
};
use crate::Error;
use crate::repository::project::{DisplayName, Project, ProjectName};
use crate::system::exclusive::Line;
use crate::system::logging::logged;
use crate::system::paths::NookDir;
use crate::system::spawn;
use crate::system::supervisor::Supervisor;

/// Long enough for everything that ends by itself.
const LONG: Duration = Duration::from_mins(1);

/// A measure that says what the test wants. Clones share it.
#[derive(Debug, Clone)]
pub(crate) struct Fake(Arc<Mutex<Says>>);

#[derive(Debug)]
pub(crate) struct Says {
    /// What is free on the disk with everything that `others` does not have.
    pub(crate) free: u64,
    /// While there is this file or directory, that disk has only 1 GB free.
    pub(crate) full_with: Option<PathBuf>,
    /// The IDs of other disks, where they are, and what they have free.
    pub(crate) others: Vec<(u64, PathBuf, u64)>,
    pub(crate) is_memory_short: bool,
    pub(crate) fails: bool,
    /// How often it was asked for a disk.
    pub(crate) asked: usize,
}

impl Fake {
    /// A machine with room for everything.
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(Says {
            free: 100_000_000_000,
            full_with: None,
            others: Vec::new(),
            is_memory_short: false,
            fails: false,
            asked: 0,
        })))
    }

    pub(crate) fn says(&self) -> MutexGuard<'_, Says> {
        self.0.lock().unwrap()
    }
}

impl Measure for Fake {
    fn disk(&self, path: &Path) -> io::Result<Disk> {
        let mut says = self.says();
        says.asked += 1;
        if says.fails {
            return Err(io::Error::other("no such call"));
        }
        let mut others = says.others.iter();
        if let Some(&(id, _, free)) = others.find(|(_, at, _)| path.starts_with(at)) {
            return Ok(Disk { id, free });
        }
        let is_full = says.full_with.as_ref().is_some_and(|path| path.exists());
        let free = if is_full { 1_000_000_000 } else { says.free };
        Ok(Disk { id: 0, free })
    }

    fn is_memory_short(&self) -> Result<bool, Error> {
        let says = self.says();
        if says.fails {
            return Err(Error::other("no such number"));
        }
        Ok(says.is_memory_short)
    }
}

/// A data directory and the project `app` with its repository.
struct Places {
    home: TempHome,
    nook: NookDir,
    project: Project,
    fake: Fake,
    room: Room,
}

impl Places {
    fn new() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let name: ProjectName = "app".parse().unwrap();
        let project = Project {
            display_name: DisplayName::from(&name),
            git_dir: home.path().join("repo/.git"),
            name,
        };
        for dir in [nook.worktrees(&project.name), project.git_dir.clone()] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::create_dir_all(nook.tmp()).unwrap();
        let (fake, room) = (Fake::new(), Room::default());
        room.measure_with(fake.clone());
        Self {
            home,
            nook,
            project,
            fake,
            room,
        }
    }

    fn short(&self, min: u64) -> Vec<ShortDisk> {
        self.room.short_disks(&self.nook, &self.project, min)
    }
}

fn short(name: &Path, free: u64, place: Place) -> ShortDisk {
    ShortDisk {
        name: name.display().to_string(),
        free,
        place,
    }
}

#[test]
fn a_disk_with_less_than_the_least_is_short_and_named_once() {
    let places = Places::new();
    places.fake.says().free = 5;
    assert_eq!(places.short(5), []);
    assert_eq!(places.short(0), []);
    let root = places.nook.root();
    assert_eq!(places.short(6), [short(root, 5, Place::Worktrees)]);
    // Before the first task, the directories are not there. The disk is that of the next one.
    fs::remove_dir_all(root).unwrap();
    assert_eq!(places.short(6), [short(root, 5, Place::Worktrees)]);
}

#[test]
fn each_disk_has_the_name_that_a_person_knows() {
    let mut places = Places::new();
    let (tmp, repo) = (places.nook.tmp(), places.home.path().join("repo"));
    let worktrees = places.nook.worktrees(&places.project.name);
    places.fake.says().others = vec![(1, tmp.clone(), 3), (2, repo.clone(), 2)];
    let of_others = [
        short(&tmp, 3, Place::Temporary),
        short(&repo, 2, Place::Repository),
    ];
    assert_eq!(places.short(5), of_others);

    // The temporary files are on the disk of Nook, and the worktrees are not.
    places.fake.says().free = 4;
    places.fake.says().others = vec![(1, worktrees.clone(), 9)];
    let root = places.nook.root().to_owned();
    assert_eq!(places.short(5), [short(&root, 4, Place::Temporary)]);
    places.fake.says().others[0].2 = 1;
    let both = [
        short(&worktrees, 1, Place::Worktrees),
        short(&root, 4, Place::Temporary),
    ];
    assert_eq!(places.short(5), both);

    let bare = places.home.path().join("app.git");
    fs::create_dir(&bare).unwrap();
    places.project.git_dir.clone_from(&bare);
    places.fake.says().free = 9;
    places.fake.says().others = vec![(1, bare.clone(), 3)];
    assert_eq!(places.short(5), [short(&bare, 3, Place::Repository)]);
}

#[test]
fn a_path_in_the_home_of_the_user_is_shown_with_a_tilde() {
    let home = Some(Path::new("/home/me"));
    for (path, home, shown) in [
        ("/home/me/.nook", home, "~/.nook"),
        ("/home/me2/.nook", home, "/home/me2/.nook"),
        ("/home/me/.nook", None, "/home/me/.nook"),
    ] {
        assert_eq!(in_home(Path::new(path), home), shown);
    }
}

#[test]
fn what_cannot_be_measured_counts_as_enough_and_the_log_says_so_once() {
    let places = Places::new();
    places.fake.says().free = 1;
    places.fake.says().is_memory_short = true;
    places.fake.says().fails = true;
    let look = || {
        assert_eq!(places.short(5), []);
        assert!(!places.room.is_memory_short());
    };
    let ((), log) = logged(look);
    let root = places.nook.root().display();
    let of_disk = format!("could not measure the disk of {root}, so nothing waits for it");
    assert_eq!(log.matches(&of_disk).count(), 1, "{log}");
    let of_memory = "could not measure the memory, so nothing waits for it";
    assert_eq!(log.matches(of_memory).count(), 1, "{log}");
    assert!(log.contains("no such call"), "{log}");
    assert_eq!(logged(look).1, "");

    places.fake.says().fails = false;
    assert_eq!(places.short(5).len(), 1);
    assert!(places.room.is_memory_short());
}

#[test]
fn without_a_measure_there_is_always_room() {
    let places = Places::new();
    let room = Room::default();
    let short = room.short_disks(&places.nook, &places.project, u64::MAX);
    assert_eq!(short, []);
    assert!(!room.is_memory_short());
}

#[test]
fn this_machine_can_be_measured() {
    let home = TempHome::new();
    let (one, two) = (home.path().join("one"), home.path().join("two"));
    fs::create_dir(&one).unwrap();
    fs::create_dir(&two).unwrap();
    let [one, two] = [one, two].map(|dir| Machine::default().disk(&dir).unwrap());
    assert_eq!(one.id, two.id);
    assert!(Machine::default().disk(&home.path().join("none")).is_err());
    Machine::default().is_memory_short().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn the_files_of_the_system_say_whether_memory_is_short() {
    let home = TempHome::new();
    let machine = Machine {
        root: home.path().to_owned(),
    };
    assert!(machine.is_memory_short().is_err());
    fs::create_dir(home.path().join("proc")).unwrap();
    for (available, is_short) in [(1, true), (4_000_000, false)] {
        let info = format!("MemTotal: 8000000 kB\nMemAvailable: {available} kB\n");
        fs::write(home.path().join("proc/meminfo"), info).unwrap();
        assert_eq!(machine.is_memory_short().unwrap(), is_short);
    }
}

#[test]
fn as_much_is_free_as_df_says() {
    let home = TempHome::new();
    let kilobytes = || Machine::default().disk(home.path()).unwrap().free / 1024;
    // Other programs write meanwhile, so what `df` says has to be between what is read before and
    // after it, once at least.
    wait_until(LONG, || {
        let before = kilobytes();
        let df = spawn::output(Command::new("df").arg("-kP").arg(home.path())).unwrap();
        let after = kilobytes();
        let text = String::from_utf8(df.stdout).unwrap();
        // The columns are: the size, what is used, what is available, and the share in percent.
        let columns: Vec<_> = text.lines().last().unwrap().split_whitespace().collect();
        let share = columns.iter().position(|it| it.ends_with('%')).unwrap();
        let says: u64 = columns[share - 1].parse().unwrap();
        let read = before.min(after)..=before.max(after) + 1;
        read.contains(&says).then_some(()).ok_or((read, text))
    });
}

#[test]
fn a_disk_with_more_free_blocks_than_32_bits_can_count_is_not_full() {
    let free_with = |blocks| {
        let mut stat = stat("/").unwrap();
        stat.f_bavail = blocks;
        free_of(&stat)
    };
    let block = free_with(1);
    assert!(block >= 512, "{block}");
    assert_eq!(free_with(1 << 33), block << 33);
}

#[test]
fn a_file_can_say_how_much_room_there_is() {
    let home = TempHome::new();
    let file = home.path().join("room");
    let told = Told(file.clone());
    let says = || {
        let disk = told.disk(home.path()).unwrap();
        (disk.free, told.is_memory_short().unwrap())
    };
    assert_eq!(says(), (u64::MAX, false));
    fs::write(&file, "3100000000 short").unwrap();
    assert_eq!(says(), (3_100_000_000, true));
    fs::write(&file, "7 enough").unwrap();
    assert_eq!(says(), (7, false));
}

/// A supervisor on a machine whose memory is short.
fn without_memory() -> (Supervisor, Fake) {
    let (supervisor, fake) = (Supervisor::new(), Fake::new());
    supervisor.room().measure_with(fake.clone());
    fake.says().is_memory_short = true;
    (supervisor, fake)
}

/// Waits as the gate `test` does, and returns how often it told that.
async fn wait(
    supervisor: &Supervisor,
    cancel: impl Future<Output = ()>,
) -> (usize, Result<(), Error>) {
    let mut told = 0;
    let tell = || {
        told += 1;
        Ok(())
    };
    let step = || "the gate \"test\"".to_owned();
    let waited = wait_for_memory(supervisor, step, pin!(cancel), &mut None, tell).await;
    let waited = waited.map(|gave_back| assert!(!gave_back, "it had no turn"));
    (told, waited)
}

#[tokio::test(start_paused = true)]
async fn an_exclusive_gate_gives_back_its_turn_only_while_it_waits_for_memory() {
    let (supervisor, fake) = without_memory();
    let _itself = supervisor.room().work();
    let line = Line::default();
    let join = || line.join(("app".parse().unwrap(), None));
    let mut turn = Some(join());
    let next = join();
    let mut wait = async || {
        let cancel = pin!(pending());
        let waited = wait_for_memory(&supervisor, String::new, cancel, &mut turn, || Ok(()));
        (waited.await.unwrap(), turn.is_some())
    };
    assert_eq!(wait().await, (false, true), "nothing else works");
    assert!(next.waits_for().is_some());

    let _other = supervisor.room().work();
    let enough = async {
        sleep(LOOK_AGAIN / 2).await;
        assert_eq!(next.waits_for(), None, "the next one has the turn");
        fake.says().is_memory_short = false;
    };
    assert_eq!(tokio::join!(wait(), enough).0, (true, false));
}

#[tokio::test(start_paused = true)]
async fn a_gate_waits_for_memory_only_while_something_else_works() {
    let (supervisor, fake) = without_memory();
    let room = supervisor.room();
    let _itself = room.work();
    let start = Instant::now();
    // It is alone, also if another one only waits.
    let other = room.work();
    let rests = room.rest();
    assert_eq!(wait(&supervisor, pending()).await.0, 0);
    drop(rests);
    assert!(room.is_at_work(), "it works again");

    // It goes on at once when the other one ends.
    let (told, waited) = {
        let waits = wait(&supervisor, pending());
        let ends = async {
            sleep(LOOK_AGAIN / 2).await;
            drop(other);
        };
        tokio::join!(waits, ends).0
    };
    waited.unwrap();
    assert_eq!((told, start.elapsed()), (1, LOOK_AGAIN / 2));

    // It looks again from time to time, and says only once that it waits.
    let _other = room.work();
    let start = Instant::now();
    let enough = async {
        sleep(LOOK_AGAIN * 5 / 2).await;
        fake.says().is_memory_short = false;
    };
    let ((told, waited), ()) = tokio::join!(wait(&supervisor, pending()), enough);
    waited.unwrap();
    assert_eq!((told, start.elapsed()), (1, LOOK_AGAIN * 3));
    assert_eq!(wait(&supervisor, pending()).await.0, 0);
}

#[tokio::test(start_paused = true)]
async fn of_two_gates_that_wait_for_each_other_one_goes_on() {
    let (supervisor, _) = without_memory();
    let start = Instant::now();
    let works = |seconds| {
        let (supervisor, work) = (&supervisor, supervisor.room().work());
        async move {
            // Both work first, so that none is alone when it looks.
            sleep(Duration::from_secs(1)).await;
            wait(supervisor, pending()).await.1.unwrap();
            let since = start.elapsed().as_secs();
            sleep(Duration::from_secs(seconds)).await;
            drop(work);
            since
        }
    };
    let (one, two) = tokio::join!(works(3), works(3));
    let mut since = [one, two];
    since.sort_unstable();
    assert_eq!(since, [1, 4]);
    assert!(!supervisor.room().is_at_work());
}

#[tokio::test(start_paused = true)]
async fn a_gate_that_waits_for_memory_can_be_stopped() {
    let (supervisor, _) = without_memory();
    let _others = [supervisor.room().work(), supervisor.room().work()];
    let (told, waited) = wait(&supervisor, ready(())).await;
    let error = waited.unwrap_err();
    assert!(matches!(&error, Error::Interrupted { step } if step == "the gate \"test\""));
    assert_eq!(told, 1);

    let (stop, stopped) = oneshot::channel::<()>();
    let waits = async {
        let waited = wait(&supervisor, pending()).await.1;
        stop.send(()).unwrap();
        waited
    };
    let stops = async {
        sleep(Duration::from_secs(1)).await;
        supervisor.shutdown().await.unwrap();
        stopped.await.unwrap();
    };
    let (waited, ()) = tokio::join!(waits, stops);
    let expected = Error::daemon_stopping().to_string();
    assert_eq!(waited.unwrap_err().to_string(), expected);
}

#[tokio::test(start_paused = true)]
async fn a_gate_that_cannot_say_that_it_waits_fails() {
    let (supervisor, _) = without_memory();
    let _others = [supervisor.room().work(), supervisor.room().work()];
    let tell = || Err(Error::other("the store failed"));
    let cancel = pin!(pending());
    let waited = wait_for_memory(&supervisor, String::new, cancel, &mut None, tell).await;
    assert_eq!(waited.unwrap_err().to_string(), "the store failed");
}
