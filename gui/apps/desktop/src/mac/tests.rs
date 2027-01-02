use std::cell::Cell;
use std::rc::Rc;

use gpui::TestAppContext;
use objc2::ClassType as _;
use objc2::rc::Retained;
use objc2::runtime::{ClassBuilder, NSObject};

use super::*;

/// Lets a window go that is in a full screen or not, and returns whether it went away.
fn goes(ended: Option<Receiver<()>>, cx: &mut TestAppContext) -> Rc<Cell<bool>> {
    let is_away = Rc::new(Cell::new(false));
    let away = Rc::clone(&is_away);
    cx.update(|cx| go(ended, move || away.set(true), cx));
    cx.run_until_parked();
    is_away
}

#[gpui::test]
fn a_window_goes_away_after_its_full_screen(cx: &mut TestAppContext) {
    assert!(goes(None, cx).get());

    let (tell, ended) = async_channel::bounded(1);
    let is_away = goes(Some(ended), cx);
    assert!(!is_away.get());
    tell.try_send(()).unwrap();
    cx.run_until_parked();
    assert!(is_away.get());
}

#[gpui::test]
fn a_window_that_is_wanted_again_stays(cx: &mut TestAppContext) {
    let (tell, ended) = async_channel::bounded(1);
    let is_away = goes(Some(ended), cx);
    cx.update(keep);
    let _ = tell.try_send(());
    cx.run_until_parked();
    assert!(!is_away.get());
}

#[gpui::test]
fn a_window_that_does_not_leave_its_full_screen_stays(cx: &mut TestAppContext) {
    let (tell, ended) = async_channel::bounded(1);
    let is_away = goes(Some(ended), cx);
    cx.executor().advance_clock(LONGEST_ANIMATION);
    cx.run_until_parked();
    assert!(tell.try_send(()).is_err(), "nobody waits for it anymore");
    cx.run_until_parked();
    assert!(!is_away.get());
}

#[test]
fn macos_asks_before_the_app_ends() {
    let may = Rc::new(Cell::new(true));
    let now = Rc::clone(&may);
    ask_before_end(move || now.get());
    // That of GPUI is not in a test.
    let delegate = ClassBuilder::new(c"NookTestDelegate", NSObject::class()).unwrap();
    let delegate = delegate.register();
    add_should_terminate(delegate);
    // SAFETY: It is an object as any other.
    let delegate: Retained<AnyObject> = unsafe { msg_send![delegate, new] };
    let ends = || -> NSApplicationTerminateReply {
        let none: Option<&AnyObject> = None;
        // SAFETY: It has these types.
        unsafe { msg_send![&*delegate, applicationShouldTerminate: none] }
    };
    assert_eq!(ends(), NSApplicationTerminateReply::TerminateNow);
    may.set(false);
    assert_eq!(ends(), NSApplicationTerminateReply::TerminateCancel);
}
