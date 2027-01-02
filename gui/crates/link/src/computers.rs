//! The computers that this one uses as a device, and its key as a device. Both are in files that
//! only the person can read. The app has no signature of a developer, so macOS would ask about the
//! Keychain again after each update.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::store::{Names, Store};
use crate::{
    ComputerRecord, Error, Invitation, PrivateKey, PublicKey, RemoteComputer, Result, pair,
};

const FILES: Names = Names {
    key: "device.key",
    list: "computers.json",
};

#[derive(Clone)]
pub struct Computers(pub(crate) Arc<Shared>);

pub(crate) struct Shared {
    store: Store,
    key: PrivateKey,
    /// In the order in which they were paired.
    records: Mutex<Vec<ComputerRecord>>,
}

impl Computers {
    /// Makes the key if there is none yet. No other app can have them open at the same time.
    pub fn open(dir: &Path) -> Result<Self> {
        let (store, key, records) = Store::open(dir, FILES)?;
        let records = Mutex::new(records);
        Ok(Self(Arc::new(Shared {
            store,
            key,
            records,
        })))
    }

    #[must_use]
    pub fn all(&self) -> Vec<ComputerRecord> {
        self.0.records().clone()
    }

    /// As [`pair`]. One that is in the list already takes the place of the one from before. With
    /// [`Error::NotSaved`], it is paired until the app is closed.
    pub fn pair(&self, invitation: &Invitation, device_name: &str) -> Result<ComputerRecord> {
        let record = pair(invitation, &self.0.key, device_name)?;
        let mut records = self.0.records();
        match records.iter_mut().find(|it| it.key == record.key) {
            Some(before) => before.clone_from(&record),
            None => records.push(record.clone()),
        }
        self.0.save(&records)?;
        Ok(record)
    }

    /// The other computer still has this one in its list, where a person can remove it.
    pub fn remove(&self, computer: PublicKey) -> Result<()> {
        let mut records = self.0.records();
        records.retain(|it| it.key != computer);
        self.0.save(&records)
    }

    /// `None` if it is not in the list anymore.
    #[must_use]
    pub fn way_to(&self, computer: PublicKey) -> Option<RemoteComputer> {
        let record = self
            .0
            .records()
            .iter()
            .find(|it| it.key == computer)?
            .clone();
        let shared = Arc::clone(&self.0);
        let way = RemoteComputer::new(self.0.key.clone(), record, move |now| shared.note(now));
        Some(way)
    }
}

impl Shared {
    fn records(&self) -> MutexGuard<'_, Vec<ComputerRecord>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, records: &Vec<ComputerRecord>) -> Result<()> {
        let saved = self.store.save(records);
        saved.map_err(|error| Error::NotSaved {
            source: Box::new(error),
        })
    }

    /// It has another name or other addresses, unless the person has removed it meanwhile.
    pub(crate) fn note(&self, now: &ComputerRecord) {
        let mut records = self.records();
        if let Some(before) = records.iter_mut().find(|it| it.key == now.key) {
            before.clone_from(now);
            // If it cannot be kept, it is heard of again with the next connection.
            let _ = self.save(&records);
        }
    }
}
