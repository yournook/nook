//! The files of a computer: its private key with the devices that may use it, and its key as a
//! device with the computers that it uses.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_words::say;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{Error, PrivateKey, PublicKey, Result};

const LOCK_FILE: &str = "lock";

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Kept {
    /// Whether the person turned devices on.
    pub(crate) is_on: bool,
    /// The one that the devices know.
    pub(crate) port: Option<u16>,
    pub(crate) devices: Vec<KeptDevice>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct KeptDevice {
    pub(crate) key: PublicKey,
    pub(crate) name: String,
    /// In seconds since 1970, as `last_seen`.
    pub(crate) paired_at: u64,
    pub(crate) last_seen: Option<u64>,
}

pub(crate) struct Store {
    dir: PathBuf,
    names: Names,
    /// No second app may listen with the same key, or write over the list of this one.
    lock: File,
}

/// What the files in the directory are called.
#[derive(Clone, Copy)]
pub(crate) struct Names {
    pub(crate) key: &'static str,
    /// Of whom this one knows.
    pub(crate) list: &'static str,
}

impl Store {
    pub(crate) fn open<T: Default + DeserializeOwned>(
        dir: &Path,
        names: Names,
    ) -> Result<(Self, PrivateKey, T)> {
        let failed = || {
            Error::io(say!(
                "could not use the directory {path}",
                path = dir.display()
            ))
        };
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(failed())?;
        fs::set_permissions(dir, Permissions::from_mode(0o700)).map_err(failed())?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join(LOCK_FILE))
            .map_err(failed())?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Error::InUse {
                dir: dir.to_owned(),
            },
            TryLockError::Error(error) => failed()(error),
        })?;
        let store = Self {
            dir: dir.to_owned(),
            names,
            lock,
        };
        let key = if let Some(bytes) = store.read(names.key)? {
            PrivateKey::from_bytes(&bytes).map_err(|_| store.is_broken(names.key))?
        } else {
            let key = PrivateKey::generate()?;
            store.write(names.key, key.as_bytes())?;
            key
        };
        let kept = match store.read(names.list)? {
            Some(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| store.is_broken(names.list))?
            }
            None => T::default(),
        };
        Ok((store, key, kept))
    }

    /// Lets the next one in, also while a thread that ends still has this. Nothing may be saved
    /// after it.
    pub(crate) fn unlock(&self) {
        // The system does it in any case when the last thread has ended.
        let _ = self.lock.unlock();
    }

    pub(crate) fn save(&self, kept: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(kept).map_err(io::Error::other);
        let bytes = bytes.map_err(Error::io(say!("could not keep the devices")))?;
        self.write(self.names.list, &bytes)
    }

    fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let path = self.dir.join(name);
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes.into())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                let what = say!("could not read {path}", path = path.display());
                Err(Error::io(what)(error))
            }
        }
    }

    /// Written beside and renamed, so that a crash leaves the old file or the new one.
    fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let path = self.dir.join(name);
        let beside = self.dir.join(format!("{name}.new"));
        let written = (|| {
            // One that a crash left could have other permissions.
            match fs::remove_file(&beside) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&beside)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&beside, &path)?;
            File::open(&self.dir)?.sync_all()
        })();
        written.map_err(Error::io(say!(
            "could not write {path}",
            path = path.display()
        )))
    }

    fn is_broken(&self, name: &str) -> Error {
        let path = self.dir.join(name);
        let what = say!(
            "could not read {path}; delete it, and pair your devices again",
            path = path.display()
        );
        Error::io(what)(io::ErrorKind::InvalidData.into())
    }
}

pub(crate) fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

pub(crate) fn time(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}
