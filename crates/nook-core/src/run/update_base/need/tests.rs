use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::system::room::tests::Fake;

const KB: u64 = 1024;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `grows`, `shrinks`, and `goes` are there.
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        fs::create_dir(home.path().join("update")).unwrap();
        fs::write(home.path().join("index"), [0; 5000]).unwrap();
        for (file, size) in [("grows", 1), ("shrinks", 20 * KB), ("goes", 8 * KB)] {
            repo.write(file, "a".repeat(size.try_into().unwrap()));
        }
        Self { home, repo }
    }

    fn blob(&self, size: u64) -> String {
        let text = "b".repeat(size.try_into().unwrap());
        fs::write(self.home.path().join("blob"), text).unwrap();
        self.repo.git(&["hash-object", "-w", "../blob"])
    }

    fn with<T>(&self, work: impl FnOnce((&Path, (&Path, &Path)), &[Listed<'_>]) -> T) -> T {
        let listed = |path, was: &str, mode: &str, blob| Listed {
            path: Path::new(path),
            was: was.to_owned(),
            mode: mode.to_owned(),
            blob,
        };
        let (file, zeros) = ("100644", "0".repeat(40));
        let files = [
            listed("grows", file, file, self.blob(10 * KB)),
            listed("shrinks", file, file, self.blob(1)),
            listed("goes", file, MISSING, zeros),
            listed("new", MISSING, file, self.blob(4 * KB)),
            listed("left-out-by-sparse", file, file, self.blob(99 * KB)),
            listed("not-fetched", MISSING, file, "1".repeat(40)),
        ];
        let home = self.home.path();
        let (update, index) = (home.join("update"), home.join("index"));
        work((&update, (self.repo.path(), &index)), &files)
    }
}

#[test]
fn what_an_update_needs_is_counted_in_whole_blocks() {
    let need = Fixture::new().with(|(dir, places), files| need(dir, places, files).unwrap());
    let expected = Need {
        nook: (4 + 20 + 8) * KB + 8 * KB + SPARE,
        place: (8 + 4) * KB + 20 * KB + 8 * KB + SPARE,
    };
    assert_eq!(need, expected);
}

#[test]
fn each_disk_has_to_have_room_for_what_goes_there() {
    let fixture = Fixture::new();
    let (room, measured) = (Room::default(), Fake::new());
    let no_room = || fixture.with(|(dir, places), files| no_room(&room, dir, places, files));
    assert_eq!(no_room().unwrap(), None, "nobody can say");

    let (nook, place) = (40 * KB + SPARE, 40 * KB + SPARE);
    let refuses = |path: &str, needed, free| {
        let place = fixture.home.path().join(path).display().to_string();
        let why = no_room().unwrap();
        assert_eq!(
            why,
            Some(WhyNotUpdated::NoRoom {
                place,
                needed,
                free
            })
        );
    };
    room.measure_with(measured.clone());
    measured.says().free = nook + place;
    assert_eq!(no_room().unwrap(), None);
    measured.says().free = nook + place - 1;
    refuses("repo", nook + place, nook + place - 1);

    let update = fixture.home.path().join("update");
    measured.says().others = vec![(7, update.clone(), nook)];
    measured.says().free = place;
    assert_eq!(no_room().unwrap(), None);
    measured.says().free = place - 1;
    refuses("repo", place, place - 1);
    measured.says().free = place;
    measured.says().others = vec![(7, update, nook - 1)];
    refuses("update", nook, nook - 1);
}
