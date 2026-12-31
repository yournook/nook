use super::*;

const LONG: Duration = Duration::from_secs(1000);

fn fails() -> Result<(), Error> {
    Err(Error::other("asked"))
}

/// What is said about `repo` when the next run would get an answer.
fn next(repo: &Path, pause: Duration) -> Result<&'static str, String> {
    let answer = unless_silent(repo, (Duration::ZERO, pause), || Ok("an answer"));
    answer.map_err(|error| error.to_string())
}

#[test]
fn a_remote_that_kept_one_run_waiting_is_not_asked_again_until_the_pause_is_over() {
    let [silent, other] = ["/silent/.git", "/other/.git"].map(Path::new);
    let error = unless_silent(silent, (Duration::ZERO, LONG), fails).unwrap_err();
    assert_eq!(error.to_string(), "asked");

    let says = "origin did not answer less than 1000 seconds ago";
    assert_eq!(next(silent, LONG), Err(says.to_owned()));
    assert_eq!(next(other, LONG), Ok("an answer"));
    assert_eq!(next(silent, Duration::ZERO), Ok("an answer"));
}

/// That costs the next run nothing, and the reason can be over by then.
#[test]
fn a_remote_that_refused_at_once_is_asked_again() {
    let repo = Path::new("/refused/.git");
    unless_silent(repo, (LONG, LONG), fails).unwrap_err();
    assert_eq!(next(repo, LONG), Ok("an answer"));
}
