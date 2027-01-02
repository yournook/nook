//! What macOS has and GPUI does not: an item in the menu bar, and a window that is away but not
//! closed.

#![expect(
    unsafe_code,
    reason = "AppKit calls back what it knows only by its name"
)]

use std::cell::RefCell;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use gpui::{App, Global, Task, Window};
use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    sel,
};
use objc2_app_kit::{
    NSApplicationTerminateReply, NSCellImagePosition, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSView, NSWindow,
    NSWindowDidExitFullScreenNotification,
};
use objc2_foundation::{
    NSActivityOptions, NSData, NSNotification, NSNotificationCenter, NSObject, NSProcessInfo,
    NSSize, NSString,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const MARK: &[u8] = include_bytes!("../assets/bundle/menu-bar.svg");
/// In points, as macOS has its own.
const MARK_SIZE: f64 = 18.;

/// Leaving a full screen takes about one second.
const LONGEST_ANIMATION: Duration = Duration::from_secs(5);

/// What a row of a menu says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    /// Below it, in small letters.
    pub about: String,
    /// Whether a line is above it.
    pub begins_part: bool,
}

struct Calls {
    /// Asked each time that the menu opens.
    lists: Box<dyn Fn() -> Vec<Row>>,
    /// Learns which of these rows it was.
    chosen: Box<dyn Fn(usize)>,
}

define_class!(
    // SAFETY: NSObject asks nothing of a subclass, and this one has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NookMenuOfItem"]
    #[ivars = Calls]
    struct MenuOfItem;

    // SAFETY: It has nothing that has to be safe.
    unsafe impl NSObjectProtocol for MenuOfItem {}

    // SAFETY: The method has the types of the protocol.
    unsafe impl NSMenuDelegate for MenuOfItem {
        #[unsafe(method(menuNeedsUpdate:))]
        fn needs_update(&self, menu: &NSMenu) {
            self.fill(menu);
        }
    }

    impl MenuOfItem {
        #[unsafe(method(choose:))]
        fn choose(&self, row: &NSMenuItem) {
            if let Ok(at) = usize::try_from(row.tag()) {
                (self.ivars().chosen)(at);
            }
        }
    }
);

impl MenuOfItem {
    fn new(calls: Calls, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(calls);
        // SAFETY: This is how an NSObject begins.
        unsafe { msg_send![super(this), init] }
    }

    fn fill(&self, menu: &NSMenu) {
        let main = self.mtm();
        menu.removeAllItems();
        for (at, row) in (self.ivars().lists)().into_iter().enumerate() {
            if row.begins_part {
                menu.addItem(&NSMenuItem::separatorItem(main));
            }
            let item = NSMenuItem::new(main);
            let title = NSString::from_str(&row.title);
            if row.about.is_empty() {
                item.setTitle(&title);
            } else if item.respondsToSelector(sel!(setSubtitle:)) {
                item.setTitle(&title);
                item.setSubtitle(Some(&NSString::from_str(&row.about)));
            } else {
                // macOS before 14.4.
                let both = format!("{} · {}", row.title, row.about);
                item.setTitle(&NSString::from_str(&both));
            }
            item.setTag(at.cast_signed());
            // SAFETY: `choose:` is above and takes a row, and the menu does not outlive its item,
            // which keeps this object.
            unsafe {
                item.setTarget(Some(self));
                item.setAction(Some(sel!(choose:)));
            }
            menu.addItem(&item);
        }
    }
}

/// In the menu bar as long as this is there.
pub struct Item {
    in_bar: Retained<NSStatusItem>,
    /// The menu itself does not keep it.
    _menu: Retained<MenuOfItem>,
    /// Without it, macOS lets an app without a window sleep, which then hears late of a task.
    _awake: Awake,
}

struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Item {
    /// What a click on a row does must not end the item at once.
    pub fn new(
        lists: impl Fn() -> Vec<Row> + 'static,
        chosen: impl Fn(usize) + 'static,
    ) -> Option<Self> {
        let main = MainThreadMarker::new()?;
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(main) {
            let mark = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(MARK));
            if let Some(mark) = &mark {
                mark.setSize(NSSize::new(MARK_SIZE, MARK_SIZE));
                // In the color of the menu bar.
                mark.setTemplate(true);
                mark.setAccessibilityDescription(Some(&NSString::from_str("nook")));
            }
            button.setImage(mark.as_deref());
            button.setImagePosition(NSCellImagePosition::ImageLeading);
        }
        let calls = Calls {
            lists: Box::new(lists),
            chosen: Box::new(chosen),
        };
        let calls = MenuOfItem::new(calls, main);
        let menu = NSMenu::new(main);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*calls)));
        item.setMenu(Some(&menu));
        let why = NSString::from_str("says which tasks need the person");
        let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep;
        let awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &why);
        Some(Self {
            in_bar: item,
            _menu: calls,
            _awake: Awake(awake),
        })
    }

    /// Beside the mark.
    pub fn say(&self, text: &str) {
        let button = MainThreadMarker::new().and_then(|main| self.in_bar.button(main));
        if let Some(button) = button {
            button.setTitle(&NSString::from_str(text));
        }
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.in_bar);
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: It is what `beginActivityWithOptions_reason` gave.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

define_class!(
    // SAFETY: NSObject asks nothing of a subclass, and this one has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NookEndOfFullScreen"]
    #[ivars = Sender<()>]
    struct EndOfFullScreen;

    impl EndOfFullScreen {
        #[unsafe(method(ended:))]
        fn ended(&self, _: &NSNotification) {
            // The second time says nothing new.
            let _ = self.ivars().try_send(());
        }
    }
);

impl EndOfFullScreen {
    /// It hears of it only as long as it is kept.
    fn of(window: &NSWindow) -> (Retained<Self>, Receiver<()>) {
        let (tell, told) = async_channel::bounded(1);
        let this = Self::alloc(window.mtm()).set_ivars(tell);
        // SAFETY: This is how an NSObject begins.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        // SAFETY: `ended:` is above and takes a notification, and the object is a window.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &this,
                sel!(ended:),
                Some(NSWindowDidExitFullScreenNotification),
                Some(window),
            );
        }
        (this, told)
    }
}

/// A window that leaves its full screen before it goes away.
struct Going(#[expect(dead_code, reason = "ends with it")] Task<()>);

impl Global for Going {}

/// Takes the window away without closing it. `activate_window` brings it back.
pub fn hide(window: &Window, cx: &mut App) {
    let Some(native) = native(window) else {
        return;
    };
    let full_screen = window.is_fullscreen().then(|| {
        // Hidden before, it would leave an empty space.
        window.toggle_fullscreen();
        EndOfFullScreen::of(&native)
    });
    let (keeps, ended) = full_screen.unzip();
    go(
        ended,
        move || {
            drop(keeps);
            native.orderOut(None);
        },
        cx,
    );
}

/// Whether it is nowhere, as after [`hide`]. [`Window::is_visible`] says something else: it is false
/// too while another window covers this one.
#[must_use]
pub fn is_away(window: &Window) -> bool {
    native(window).is_some_and(|native| !native.isVisible() && !native.isMiniaturized())
}

/// After a full screen has `ended`, if there is one. If that does not happen, the window stays.
fn go(ended: Option<Receiver<()>>, away: impl FnOnce() + 'static, cx: &mut App) {
    // Not at once, because GPUI hears of it while it goes.
    let going = cx.spawn(async move |cx| {
        if let Some(ended) = ended {
            let gives_up = ended.clone();
            let executor = cx.background_executor().clone();
            let _patience = cx.spawn(async move |_| {
                executor.timer(LONGEST_ANIMATION).await;
                gives_up.close();
            });
            if ended.recv().await.is_err() {
                return;
            }
        }
        away();
    });
    cx.set_global(Going(going));
}

/// The person wants the window, so it does not go away anymore.
pub fn keep(cx: &mut App) {
    if cx.has_global::<Going>() {
        cx.remove_global::<Going>();
    }
}

thread_local! {
    /// Whether the app may end now.
    static MAY_END: RefCell<Option<Box<dyn Fn() -> bool>>> = RefCell::default();
}

type ShouldTerminate =
    extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply;

/// Asks this before every end of the app, also one that comes from the Dock, or with that of the
/// computer. GPUI does not, so its delegate gets the method here.
pub fn ask_before_end(may_end: impl Fn() -> bool + 'static) {
    MAY_END.with_borrow_mut(|it| *it = Some(Box::new(may_end)));
    if let Some(delegate) = AnyClass::get(c"GPUIApplicationDelegate") {
        add_should_terminate(delegate);
    }
}

fn add_should_terminate(delegate: &AnyClass) {
    let method: ShouldTerminate = should_terminate;
    // SAFETY: The types are those of `applicationShouldTerminate:`, which takes an object and
    // returns an unsigned integer, and AppKit calls it on the main thread. If the class has the
    // method already, this changes nothing.
    unsafe {
        class_addMethod(
            std::ptr::from_ref(delegate).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<ShouldTerminate, Imp>(method),
            c"Q@:@".as_ptr(),
        );
    }
}

extern "C-unwind" fn should_terminate(
    _: &AnyObject,
    _: Sel,
    _: *mut AnyObject,
) -> NSApplicationTerminateReply {
    let may_end = MAY_END.with_borrow(|it| it.as_ref().is_none_or(|may_end| may_end()));
    if may_end {
        NSApplicationTerminateReply::TerminateNow
    } else {
        NSApplicationTerminateReply::TerminateCancel
    }
}

/// There is none behind the windows of tests and pictures.
fn native(window: &Window) -> Option<Retained<NSWindow>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI gives its own view, which is there as long as the window.
    unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()
}

#[cfg(test)]
mod tests;
