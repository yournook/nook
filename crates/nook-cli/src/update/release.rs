//! `scripts/release.sh` makes these files. The system's `curl` and `tar` get and unpack them, as in
//! `scripts/install.sh`.

use std::env::consts::ARCH;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, ensure};
use nook_client::update::{Target, Version};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

const RELEASES: &str = "https://github.com/yournook/nook/releases";

/// What is written in the notes of a release is only here, because the files of a release are made
/// before them.
const API: &str = "https://api.github.com/repos/yournook/nook/releases/tags";

/// Another address for the files. Only the user can set it: there is no such setting, because a
/// `nook.toml` can come from anyone who writes to a repository.
const DOWNLOAD_URL: &str = "NOOK_DOWNLOAD_URL";

#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    GitHub,
    Directory(String),
}

/// The files of one release, as far as they are needed.
#[derive(Debug)]
pub struct Files {
    version: Version,
    base: String,
    dir: TempDir,
    /// The checksum of each file, as the release says.
    sums: String,
}

/// One of them, which is not checked yet.
#[derive(Debug)]
pub struct Archive {
    path: PathBuf,
    name: String,
    checksum: String,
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

    /// The formula for Homebrew says it, which every release has. Unlike the API of GitHub, a file
    /// has no limit of requests.
    pub fn newest(&self) -> anyhow::Result<Version> {
        let base = match self {
            Self::GitHub => format!("{RELEASES}/latest/download"),
            Self::Directory(url) => url.clone(),
        };
        let dir = tempfile::tempdir()?;
        let formula = download(&base, "nook.rb", dir.path(), &[])?;
        let formula = String::from_utf8_lossy(&formula);
        let version = formula
            .lines()
            .find_map(|line| line.trim().strip_prefix("version \"")?.strip_suffix('"'));
        let version = version.with_context(|| format!("{base}/nook.rb names no version"))?;
        Ok(version.parse()?)
    }

    /// What is new in `version`, in the words of its release. Nobody has checked the text.
    pub fn notes(&self, version: Version) -> anyhow::Result<String> {
        let (base, name) = match self {
            Self::GitHub => (API.to_owned(), format!("v{version}")),
            Self::Directory(url) => (url.clone(), "release.json".to_owned()),
        };
        let dir = tempfile::tempdir()?;
        // A person can wait for it, and the version is enough for an update.
        let limits = ["--max-time", "15", "--max-filesize", "1000000"];
        let release = download(&base, &name, dir.path(), &limits)?;
        let release: Release = serde_json::from_slice(&release)?;
        Ok(release.body)
    }

    pub fn files(&self, version: Version) -> anyhow::Result<Files> {
        // Not the latest one, which may be another by now.
        let base = match self {
            Self::GitHub => format!("{RELEASES}/download/v{version}"),
            Self::Directory(url) => url.clone(),
        };
        let dir = tempfile::tempdir()?;
        let sums = download(&base, "SHA256SUMS", dir.path(), &[])?;
        Ok(Files {
            version,
            base,
            dir,
            sums: String::from_utf8_lossy(&sums).into_owned(),
        })
    }
}

/// What GitHub says of a release, as far as it is needed.
#[derive(Debug, Deserialize)]
struct Release {
    body: String,
}

impl Files {
    /// Where its files are until they are in their places.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    pub fn download(&self, target: Target) -> anyhow::Result<Archive> {
        let name = match target {
            Target::Nook if cfg!(target_os = "macos") => format!("nook-{ARCH}-apple-darwin.tar.gz"),
            Target::Nook => format!("nook-{ARCH}-unknown-linux-musl.tar.gz"),
            Target::App => "nook-app-aarch64-apple-darwin.tar.gz".to_owned(),
        };
        let lines = self.sums.lines();
        let checksum = lines
            .filter_map(|line| line.split_once("  "))
            .find_map(|(sum, of)| (of == name).then(|| sum.to_owned()));
        let checksum =
            checksum.with_context(|| format!("the release {} has no {name}", self.version))?;
        download(&self.base, &name, self.dir(), &[])?;
        Ok(Archive {
            path: self.dir().join(&name),
            name,
            checksum,
        })
    }
}

impl Archive {
    /// Unpacks only `part` into the directory `to`, if the checksum is right. Other files, such as
    /// licenses, are not needed.
    pub fn unpack(&self, part: &str, to: &Path, options: &[&str]) -> anyhow::Result<()> {
        let Self {
            path,
            name,
            checksum,
        } = self;
        let sum = Sha256::digest(read(path)?);
        ensure!(
            format!("{sum:x}") == *checksum,
            "the checksum of {name} is wrong, so nook was not changed. Try again later."
        );
        let tar = Command::new("tar")
            .arg("-xzf")
            .arg(path)
            .arg("-C")
            .arg(to)
            .args(options)
            .arg(part)
            .stdin(Stdio::null())
            .output()
            .context("could not run tar")?;
        ensure!(
            tar.status.success(),
            "could not unpack {name}: {}",
            String::from_utf8_lossy(&tar.stderr).trim()
        );
        Ok(())
    }
}

/// The request says nothing but the address and that it comes from nook.
fn download(base: &str, name: &str, dir: &Path, limits: &[&str]) -> anyhow::Result<Vec<u8>> {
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
        .args(limits)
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
    read(&path)
}

fn read(path: &Path) -> anyhow::Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("could not read {}", path.display()))
}

#[cfg(test)]
mod tests;
