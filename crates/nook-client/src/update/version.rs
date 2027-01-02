use std::fmt;
use std::str::FromStr;

use nook_protocol::Error;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version([u64; 3]);

impl Version {
    #[must_use]
    pub fn own() -> Self {
        nook_protocol::VERSION.parse().expect("it is three numbers")
    }

    /// Whether this nook looks for its data where [`DATA_DIR`](nook_protocol::paths::DATA_DIR) says.
    #[must_use]
    pub fn knows_data_dir(self) -> bool {
        self > Self([0, 1, 0])
    }

    /// Whether `nook self update` of this nook can update the app too, and say each step.
    #[must_use]
    pub(super) fn updates_app(self) -> bool {
        self > Self([0, 1, 1])
    }

    /// It is made of the version alone, so no text from elsewhere decides what a browser opens.
    #[must_use]
    pub fn page(self) -> String {
        format!("https://github.com/yournook/nook/releases/tag/v{self}")
    }
}

impl FromStr for Version {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let parts: Result<Vec<u64>, _> = text.split('.').map(str::parse).collect();
        let parts = parts.ok().and_then(|parts| parts.try_into().ok());
        parts
            .map(Self)
            .ok_or_else(|| Error::other(format!("{text:?} is not a version, such as 0.1.0")))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self([major, minor, patch]) = self;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// As text. What is kept in the data directory has the three numbers, because older versions read
/// that.
pub(super) mod as_text {
    use serde::{Deserialize as _, Deserializer, Serializer, de};

    use super::Version;

    pub(crate) fn serialize<S: Serializer>(version: &Version, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(version)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Version, D::Error> {
        let text = String::deserialize(from)?;
        text.parse().map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests;
