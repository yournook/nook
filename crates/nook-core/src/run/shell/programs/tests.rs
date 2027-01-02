use std::process::{Child, Stdio};

use nook_test_support::wait_until;

use super::*;
use crate::system::supervisor::names;

/// Ends with this test, because its input does.
struct Waits(Child);

impl Waits {
    fn new() -> Self {
        let mut cat = std::process::Command::new("cat");
        let cat = crate::system::spawn::spawn_blocking(cat.stdin(Stdio::piped())).unwrap();
        let id = cat.id().cast_signed();
        wait_until(std::time::Duration::from_secs(60), || {
            let name = names().unwrap().remove(&id);
            (name.as_deref() == Some("cat")).then_some(()).ok_or(name)
        });
        Self(cat)
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// The session is that of this test, in which others can run at the same time.
#[tokio::test]
async fn what_was_there_before_a_person_typed_is_no_program_of_theirs() {
    let at_prompt = AtPrompt::default();
    at_prompt.note().await;
    assert_eq!(at_prompt.programs().unwrap(), [""; 0], "no shell runs yet");
    at_prompt.set_shell(getsid(None).unwrap().as_raw().cast_unsigned());
    let helper = Waits::new();
    assert_eq!(at_prompt.programs().unwrap(), [""; 0], "nobody has typed");

    at_prompt.note().await;
    let program = Waits::new();
    at_prompt.note().await;

    let there = at_prompt.there.get().unwrap();
    let is_known = |it: &Waits| there.contains(&(it.0.id().cast_signed(), "cat".to_owned()));
    assert!(is_known(&helper) && !is_known(&program));
    assert!(at_prompt.programs().unwrap().contains(&"cat".to_owned()));
}
