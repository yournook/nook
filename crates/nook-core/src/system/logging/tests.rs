use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use nook_test_support::TempHome;
use tracing::level_filters::LevelFilter;

use super::{LogSink, build_filter, build_subscriber};

#[test]
fn invalid_filter_is_rejected() {
    let message = build_filter("nook_core=nonsense", LevelFilter::WARN)
        .unwrap_err()
        .to_string();
    assert!(
        message.starts_with("invalid NOOK_LOG value \"nook_core=nonsense\": "),
        "{message}"
    );
}

#[test]
fn valid_filters_are_accepted() {
    for value in ["", "debug", "nook_core=trace,warn"] {
        assert!(build_filter(value, LevelFilter::WARN).is_ok(), "{value:?}");
    }
}

#[test]
fn file_sink_appends_events_at_its_default_level() {
    let home = TempHome::new();
    let path = home.path().join("nested").join("nook.log");
    let sink = LogSink::File(path.clone());

    let subscriber = build_subscriber(sink, "").expect("subscriber should build");
    tracing::subscriber::with_default(subscriber, || {
        tracing::info!("hello from the file sink");
        tracing::debug!("hidden by the default level");
    });

    let contents = std::fs::read_to_string(&path).expect("log file should exist");
    assert!(contents.contains("hello from the file sink"), "{contents}");
    assert!(
        !contents.contains("hidden by the default level"),
        "{contents}"
    );
    assert!(!contents.contains('\u{1b}'), "{contents:?}");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
}

#[test]
fn unopenable_log_file_is_reported() {
    let home = TempHome::new();
    let Err(error) = build_subscriber(LogSink::File(home.path().to_owned()), "") else {
        panic!("a directory was opened as a log file");
    };
    assert_eq!(
        error.to_string(),
        format!("could not open the log file {}", home.path().display())
    );
}
