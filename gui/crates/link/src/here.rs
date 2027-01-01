//! How this computer is called and where it can be reached.

use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The name that the person gave this computer.
#[must_use]
pub fn computer_name() -> String {
    system_name("ComputerName").unwrap_or_else(|| "This computer".to_owned())
}

/// The name for the local network and the addresses, without those that only this computer or one
/// cable can reach.
pub(crate) fn hosts() -> Vec<String> {
    /// A Mac has several for each network, and a code has to stay small.
    const IPV6: usize = 2;
    let found = if_addrs::get_if_addrs().unwrap_or_default();
    let found = found.iter().filter(|it| it.is_oper_up());
    let found = found.filter(|it| !it.is_loopback() && !it.is_link_local());
    let (v4, v6): (Vec<_>, Vec<_>) = found
        .map(if_addrs::Interface::ip)
        .partition(IpAddr::is_ipv4);
    let addresses = v4.into_iter().chain(v6.into_iter().take(IPV6));
    let mut hosts: Vec<String> = addresses.map(|it| it.to_string()).collect();
    hosts.extend(system_name("LocalHostName").map(|name| format!("{name}.local")));
    hosts.truncate(crate::code::MOST_HOSTS);
    hosts
}

/// As it was at most a minute ago. It takes some milliseconds to find out, and a device opens a
/// connection for each request.
pub(crate) fn hosts_lately() -> Vec<String> {
    static LATELY: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
    let mut lately = LATELY.lock().unwrap_or_else(PoisonError::into_inner);
    let is_new = |(at, _): &&(Instant, _)| at.elapsed() < Duration::from_mins(1);
    if let Some((_, hosts)) = lately.as_ref().filter(is_new) {
        return hosts.clone();
    }
    let hosts = hosts();
    *lately = Some((Instant::now(), hosts.clone()));
    hosts
}

/// The host name of the system does not do, because a network can change it.
fn system_name(key: &str) -> Option<String> {
    let output = Command::new("/usr/sbin/scutil")
        .args(["--get", key])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let name = String::from_utf8(output.stdout).ok()?;
    let name = name.trim();
    (output.status.success() && !name.is_empty()).then(|| name.to_owned())
}
