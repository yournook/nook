use std::path::Path;
use std::time::Duration;

use nook_presets::Preset;

use crate::records::config;
use crate::records::config::{ConfigFile, Settings};
use crate::run::retry::rule::{Failure, RetryRule};

/// The rule for these lines of the `[retry]` of `~/.nook/nook.toml` and of the project.
fn rule(home: &str, project: &str) -> RetryRule {
    let read = |file, lines: &str| Settings::parse(file, &format!("[retry]\n{lines}")).unwrap();
    let home = read(ConfigFile::Home, home);
    config::merge(home, read(ConfigFile::Project, project)).retry
}

#[test]
fn nothing_is_retried_without_the_section() {
    let retry = config::merge(Settings::default(), Settings::default()).retry;
    assert_eq!(retry.max, 0);
    assert_eq!(retry, rule("", ""));
}

#[test]
fn each_key_of_the_project_wins_over_the_same_one_of_the_home() {
    let home = "max = 7\nwait = \"7s\"\non = [\"agent\"]";
    let merged = |max, wait, on: &[Failure]| RetryRule {
        max,
        wait: Duration::from_secs(wait),
        on: on.to_vec(),
    };
    let all = [Failure::Check, Failure::Agent, Failure::Timeout];
    assert_eq!(rule(home, ""), merged(7, 7, &[Failure::Agent]));
    assert_eq!(rule(home, "max = 0"), merged(0, 7, &[Failure::Agent]));
    assert_eq!(rule("max = 7", "wait = \"8s\""), merged(7, 8, &all));
    assert_eq!(rule(home, "on = []"), merged(7, 7, &[]));
    assert_eq!(
        rule("", "max = 2\non = [\"timeout\", \"check\"]"),
        merged(2, 60, &[Failure::Timeout, Failure::Check])
    );
}

#[test]
fn every_value_that_is_not_valid_is_reported_with_its_key() {
    let text = "[retry]\nmax = -1\nwait = \"0s\"\non = [\"agent\", \"setup\"]\ntimes = 1\n";
    let message = Settings::parse(ConfigFile::Project, text)
        .unwrap_err()
        .to_string();
    for line in [
        "retry.max: must be from 0 to 4294967295",
        "retry.wait: invalid duration \"0s\": must be greater than zero",
        "retry.on[1]: unknown value \"setup\", expected \"check\", \"agent\", or \"timeout\"",
        "retry.times: ",
    ] {
        assert!(message.contains(&format!("\n{line}")), "{message}");
    }
    assert_eq!(message.lines().count(), 5, "{message}");
}

#[test]
fn a_new_file_allows_one_retry_and_shows_the_defaults() {
    let presets = [Preset::named("none").unwrap()];
    let none = Path::new("/none");
    let text = nook_presets::draft(none, &presets, |_| false, |_| String::new()).text;
    let retry = |text: &str| {
        let settings = Settings::parse(ConfigFile::Project, text).unwrap();
        config::merge(Settings::default(), settings).retry
    };
    let expected = RetryRule {
        max: 1,
        ..RetryRule::default()
    };
    assert_eq!(retry(&text), expected);
    let shown = text
        .replace("# wait =", "wait =")
        .replace("# on = [", "on = [");
    assert_ne!(shown, text);
    assert_eq!(retry(&shown), expected);
}
