use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use jiff::tz::{Offset, TimeZone};
use nook_app_link::{ComputerRecord, PrivateKey, RemoteComputer, Rights};
use nook_app_model::card::Now;
use nook_app_model::{Follow, Machine, MachineId, ProjectKey, Snapshot, TaskKey};

use crate::Problem;
use crate::kept::Kept;
use crate::sending::Sending;
use crate::task::TaskScreen;

/// Called from threads of its own.
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    /// Something new is to be drawn.
    fn changed(&self);
    /// The computer has another name, other addresses, or gives other rights. Keep the record.
    fn record_changed(&self, name: String, record: String);
}

/// A paired computer. It connects by itself and again whenever the connection is lost, as long as
/// this object lives.
#[derive(uniffi::Object)]
pub struct Computer {
    pub(crate) machine: Machine,
    remote: Arc<RemoteComputer>,
    kept: Mutex<Kept>,
    pub(crate) sending: Sending,
    zone: Mutex<TimeZone>,
}

/// What this device may do there.
#[derive(uniffi::Record)]
pub struct RightsView {
    pub name: String,
    pub explanation: String,
    pub can_start_tasks: bool,
}

pub(crate) fn text_of(record: &ComputerRecord) -> String {
    serde_json::to_string(record).expect("a record has only text and numbers")
}

#[uniffi::export]
impl Computer {
    /// Returns at once. `dir` is only for what this device knows of this computer.
    #[uniffi::constructor]
    pub fn open(
        key: &[u8],
        record: &str,
        dir: &str,
        listener: Arc<dyn Listener>,
    ) -> Result<Arc<Self>, Problem> {
        let key = PrivateKey::from_bytes(key)?;
        let record: ComputerRecord = serde_json::from_str(record).map_err(|_| {
            Problem::new("What is known of this computer is broken. Pair it again.")
        })?;
        let (id, name) = (MachineId(record.key.to_string()), record.name.clone());
        let keeps = Arc::clone(&listener);
        let remote = RemoteComputer::new(key, record, move |record| {
            keeps.record_changed(record.name.clone(), text_of(record));
        });
        let remote = Arc::new(remote);
        let way = Arc::clone(&remote);
        let follow = Follow { usage: false };
        let machine = Machine::follow(id, &name, way, follow, move || listener.changed());
        Ok(Arc::new(Self {
            machine,
            remote,
            kept: Mutex::new(Kept::read(PathBuf::from(dir))),
            sending: Sending::default(),
            zone: Mutex::new(TimeZone::UTC),
        }))
    }

    /// Of the place where the person is now. Times are said in it.
    pub fn set_utc_offset(&self, seconds: i32) {
        if let Ok(offset) = Offset::from_seconds(seconds) {
            let mut zone = self.zone.lock().unwrap_or_else(PoisonError::into_inner);
            *zone = TimeZone::fixed(offset);
        }
    }

    /// For an app that comes back from the background, and for a person who does not want to wait.
    pub fn connect_again(&self) {
        self.machine.connect_again();
    }

    pub fn rights(&self) -> RightsView {
        let rights = self.may();
        RightsView {
            name: rights.name().to_owned(),
            explanation: rights.in_full().to_owned(),
            can_start_tasks: rights == Rights::Everything,
        }
    }

    pub fn task(self: Arc<Self>, project: &str, number: u64) -> Result<Arc<TaskScreen>, Problem> {
        let key = self.key(project, number)?;
        Ok(Arc::new(TaskScreen::new(self, key)))
    }
}

impl Computer {
    pub(crate) fn may(&self) -> Rights {
        self.remote.rights()
    }

    pub(crate) fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn snapshot(&self) -> Arc<Snapshot> {
        self.machine.snapshot()
    }

    pub(crate) fn project(&self, name: &str) -> Result<ProjectKey, Problem> {
        let gone = || Problem::new("This project is not there anymore.");
        Ok(ProjectKey {
            machine: self.machine.id(),
            project: name.parse().map_err(|_| gone())?,
        })
    }

    fn key(&self, project: &str, number: u64) -> Result<TaskKey, Problem> {
        let id = nook_app_model::nook_protocol::task::TaskId::new(number);
        let id = id.ok_or_else(|| Problem::new("This task is not there anymore."))?;
        Ok(self.project(project)?.task(id))
    }

    pub(crate) fn now<T>(&self, tell: impl FnOnce(Now<'_>) -> T) -> T {
        let zone = self.zone.lock().unwrap_or_else(PoisonError::into_inner);
        tell(Now {
            at: SystemTime::now(),
            zone: &zone,
        })
    }
}
