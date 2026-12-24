//! The files of a release, which `scripts/release.sh` makes. The system's `curl` and `tar` get
//! and unpack them, as in `scripts/install.sh`.

use std::env::consts::ARCH;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, ensure};
use nook_core::update::Version;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

const RELEASES: &str = "https://github.com/yournook/nook/releases";

/// The environment variable with another address for the files. Only the user can set it: there
/// is no such setting, because a `nook.toml` can come from anyone who writes to a repository.
const DOWNLOAD_URL: &str = "NOOK_DOWNLOAD_URL";

/// Where the files of the releases are.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    GitHub,
    /// The address of a directory with the files of one release.
    Directory(String),
}

/// A program that was downloaded, until this is dropped.
#[derive(Debug)]
pub struct Download(TempDir);

impl Download {
    pub fn program(&self) -> PathBuf {
        self.0.path().join("nook")
    }
}

impl Source {
    pub fn from_environment() -> anyhow::Result<Self> {
        let url = std::env::var_os(DOWNLOAD_URL).unwrap_or_default();
        Self::at(&url.to_string_lossy())
    }

    fn at(url: &str) -> anyhow::Result<Self> {
        if url.is_empty() {
            return Ok(Self::GitHub);
        }
        ensure!(
            url.starts_with("https://") || url.starts_with("file:///"),
            "{DOWNLOAD_URL} has to begin with https:// or file:///, but it is {url}"
        );
        Ok(Self::Directory(url.trim_end_matches('/').to_owned()))
    }

    /// The version of the newest release. The formula for Homebrew says it, which every release
    /// has. Unlike the API of GitHub, a file has no limit of requests.
    pub fn newest(&self) -> anyhow::Result<Version> {
        let base = match self {
            Self::GitHub => format!("{RELEASES}/latest/download"),
            Self::Directory(url) => url.clone(),
        };
        let dir = tempfile::tempdir()?;
        let formula = download(&base, "nook.rb", dir.path())?;
        let formula = String::from_utf8_lossy(&formula);
        let version = formula
            .lines()
            .find_map(|line| line.trim().strip_prefix("version \"")?.strip_suffix('"'));
        let version = version.with_context(|| format!("{base}/nook.rb names no version"))?;
        Ok(version.parse()?)
    }

    /// Downloads the program of `version` for this system, whose checksum has to be right.
    pub fn download(&self, version: Version) -> anyhow::Result<Download> {
        // Not the latest one, which may be another by now.
        let base = match self {
            Self::GitHub => format!("{RELEASES}/download/v{version}"),
            Self::Directory(url) => url.clone(),
        };
        let system = if cfg!(target_os = "macos") {
            "apple-darwin"
        } else {
            "unknown-linux-musl"
        };
        let archive = format!("nook-{ARCH}-{system}.tar.gz");
        let dir = tempfile::tempdir()?;
        let sums = download(&base, "SHA256SUMS", dir.path())?;
        let sums = String::from_utf8_lossy(&sums);
        let expected = sums
            .lines()
            .filter_map(|line| line.split_once("  "))
            .find_map(|(sum, name)| (name == archive).then_some(sum));
        let expected =
            expected.with_context(|| format!("the release {version} has no {archive}"))?;
        let sum = Sha256::digest(download(&base, &archive, dir.path())?);
        ensure!(
            format!("{sum:x}") == expected,
            "the checksum of {archive} is wrong, so nook was not changed. Try again later."
        );
        // Other files in the archive, such as licenses, are not needed.
        let tar = Command::new("tar")
            .arg("-xzf")
            .arg(dir.path().join(&archive))
            .arg("-C")
            .arg(dir.path())
            .arg("nook")
            .stdin(Stdio::null())
            .output()
            .context("could not run tar")?;
        ensure!(
            tar.status.success(),
            "could not unpack {archive}: {}",
            String::from_utf8_lossy(&tar.stderr).trim()
        );
        Ok(Download(dir))
    }
}

/// Downloads the file `name` in `base` into `dir`, and returns what is in it. The request says
/// nothing but the address and that it comes from nook.
fn download(base: &str, name: &str, dir: &Path) -> anyhow::Result<Vec<u8>> {
    let url = format!("{base}/{name}");
    let path = dir.join(name);
    let curl = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--globoff",
        ])
        .args(["--proto", "=https,file", "--proto-redir", "=https"])
        // It gives up if nothing comes, but not if a lot comes slowly.
        .args([
            "--connect-timeout",
            "30",
            "--speed-limit",
            "1",
            "--speed-time",
            "30",
        ])
        .args(["--user-agent", "nook", "--output"])
        .arg(&path)
        .arg(&url)
        .stdin(Stdio::null())
        .output()
        .context("could not run curl")?;
    ensure!(
        curl.status.success(),
        "could not download {url}: {}",
        String::from_utf8_lossy(&curl.stderr).trim()
    );
    fs::read(&path).with_context(|| format!("could not read {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::Source;

    #[test]
    fn the_files_come_from_github_or_over_an_encrypted_address_or_from_a_file() {
        assert_eq!(Source::at("").unwrap(), Source::GitHub);
        for url in ["https://example.com/nook", "file:///tmp/files"] {
            let directory = Source::Directory(url.to_owned());
            assert_eq!(Source::at(url).unwrap(), directory);
            assert_eq!(Source::at(&format!("{url}/")).unwrap(), directory);
        }
        for url in ["http://example.com", "file://host/files", "/tmp/files"] {
            let error = Source::at(url).unwrap_err().to_string();
            assert!(error.ends_with(&format!("but it is {url}")), "{error}");
        }
    }
}
