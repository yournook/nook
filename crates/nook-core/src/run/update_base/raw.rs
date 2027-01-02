//! A path as it is, also if it is not UTF-8.

use std::ffi::OsString;
use std::ops::Deref;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "Vec<u8>", into = "Vec<u8>")]
pub(super) struct Raw(PathBuf);

impl From<PathBuf> for Raw {
    fn from(path: PathBuf) -> Self {
        Self(path)
    }
}

impl From<Vec<u8>> for Raw {
    fn from(bytes: Vec<u8>) -> Self {
        Self(OsString::from_vec(bytes).into())
    }
}

impl From<Raw> for Vec<u8> {
    fn from(path: Raw) -> Self {
        path.0.into_os_string().into_vec()
    }
}

impl Deref for Raw {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}
