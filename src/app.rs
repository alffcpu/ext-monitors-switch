//! Menu bar UI: status item, menu with one switch per external display, events.

use std::cell::{OnceCell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSAutoresizingMaskOptions, NSColor, NSControlSize,
    NSControlStateValueOff, NSControlStateValueOn, NSFont, NSImage, NSLineBreakMode, NSMenu,
    NSMenuDelegate, NSMenuItem, NSScreen, NSStatusBar, NSStatusItem, NSSwitch, NSTextField,
    NSVariableStatusItemLength, NSView, NSWorkspace, NSWorkspaceDidWakeNotification,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceScreensDidWakeNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    ns_string, MainThreadMarker, NSBundle, NSError, NSNotification, NSNumber, NSObject,
    NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};

use crate::cg::{self, DisplayId};
use crate::display::{Error, Model, Monitor, RealSys, Rescue};
use crate::i18n;

const ROW_W: f64 = 280.0;
const ROW_H: f64 = 28.0;
const ROW_INSET: f64 = 14.0;
const MESSAGE_TAG: isize = -1;
const HINT_TAG: isize = -2;
const APPLY_DELAY_MS: u64 = 1500;

thread_local! {
    static MODEL: RefCell<Option<Model<RealSys>>> = const { RefCell::new(None) };
    static LAST_LIST: RefCell<Vec<Monitor>> = const { RefCell::new(Vec::new()) };
    static MESSAGE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// All model access happens on the main thread. Invariant: nothing reachable from a CG
/// reconfiguration callback calls this (CG calls those callbacks synchronously from inside
/// our own display transactions, while the model is borrowed).
fn with_model<R>(f: impl FnOnce(&mut Model<RealSys>) -> R) -> R {
    MODEL.with(|m| f(m.borrow_mut().get_or_insert_with(Model::load)))
}

/// Like [`with_model`] but returns `None` instead of panicking if the model is busy
/// (used by callbacks that arrive from the main queue and can simply run again later).
fn try_with_model<R>(f: impl FnOnce(&mut Model<RealSys>) -> R) -> Option<R> {
    MODEL.with(|m| {
        let mut b = m.try_borrow_mut().ok()?;
        Some(f(b.get_or_insert_with(Model::load)))
    })
}

fn screen_name(id: DisplayId) -> Option<String> {
    let mtm = MainThreadMarker::new()?;
    for screen in NSScreen::screens(mtm).iter() {
        let desc = screen.deviceDescription();
        let Some(num) = desc.objectForKey(ns_string!("NSScreenNumber")) else { continue };
        let Ok(num) = num.downcast::<NSNumber>() else { continue };
        if num.unsignedIntValue() == id {
            return Some(screen.localizedName().to_string());
        }
    }
    None
}

fn error_text(e: &Error) -> String {
    let t = i18n::t();
    match e {
        Error::LastDisplay => t.last_display.to_owned(),
        Error::Unsupported => t.unsupported.to_owned(),
        Error::Gone => t.gone.to_owned(),
        Error::Cg(c) => format!("{} {c}", t.failed),
    }
}

// ---- deferred work: debounced reconfiguration / wake events, rescue, retries ----

static APPLY_GEN: AtomicUsize = AtomicUsize::new(0);
static RETRIES: AtomicUsize = AtomicUsize::new(0);
const MAX_RETRIES: usize = 4;
const RESCUE_CHECK_MS: u64 = 3_200;

/// A new event: start a fresh retry budget.
fn schedule_apply(ms: u64) {
    RETRIES.store(0, Ordering::SeqCst);
    schedule(ms);
}

fn schedule(ms: u64) {
    let gen = APPLY_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    cg::after_ms(ms, gen, apply_tick);
}

extern "C" fn apply_tick(ctx: *mut c_void) {
    if ctx as usize != APPLY_GEN.load(Ordering::SeqCst) {
        return; // superseded by a newer event
    }
    if !run_tick() {
        cg::after_ms(300, ctx as usize, apply_tick); // model busy: try again shortly
    }
}

/// Rescue first, then saved state. Returns false if the model was busy.
fn run_tick() -> bool {
    let Some((rescue, skipped)) = try_with_model(|m| (m.rescue(), m.apply_saved(screen_name))) else {
        return false;
    };
    match rescue {
        // "No screen" must be confirmed by a second look; this never gives up.
        Rescue::Pending => schedule(RESCUE_CHECK_MS),
        // Check that a screen really came back.
        Rescue::Done if RETRIES.fetch_add(1, Ordering::SeqCst) < MAX_RETRIES => schedule(RESCUE_CHECK_MS),
        // A display kept on by the guard may only be waiting for another screen to wake up.
        _ if skipped > 0 && RETRIES.fetch_add(1, Ordering::SeqCst) < MAX_RETRIES => schedule(APPLY_DELAY_MS * 3),
        _ => {}
    }
    true
}

/// Must not touch the model (see [`with_model`]): it only schedules work on the main queue.
extern "C" fn on_reconfigure(_id: DisplayId, flags: u32, _user: *mut c_void) {
    if flags & cg::FLAG_BEGIN == 0 {
        // Added / removed / enabled / disabled: re-check saved state and the rescue rule.
        schedule_apply(APPLY_DELAY_MS);
    }
}

extern "C" fn on_signal(ctx: *mut c_void) {
    if try_with_model(|m| m.restore_all()).is_none() {
        cg::after_ms(100, ctx as usize, on_signal);
        return;
    }
    std::process::exit(0);
}

// ---- login item (SMAppService, macOS 13+) ----

#[link(name = "ServiceManagement", kind = "framework")]
extern "C" {}

fn running_from_bundle() -> bool {
    NSBundle::mainBundle().bundlePath().to_string().ends_with(".app")
}

fn login_service() -> Option<Retained<AnyObject>> {
    let cls = AnyClass::get(c"SMAppService")?;
    // SAFETY: +[SMAppService mainAppService] returns an autoreleased instance.
    unsafe { msg_send![cls, mainAppService] }
}

fn login_enabled() -> bool {
    login_service().is_some_and(|s| {
        // SAFETY: -status returns SMAppServiceStatus (NSInteger). 1 = enabled, 2 = requires approval.
        let st: isize = unsafe { msg_send![&*s, status] };
        st == 1 || st == 2
    })
}

fn set_login(on: bool) -> bool {
    let Some(s) = login_service() else { return false };
    // SAFETY: both methods take NSError** and return BOOL.
    let r: Result<(), Retained<NSError>> = unsafe {
        if on {
            msg_send![&*s, registerAndReturnError: _]
        } else {
            msg_send![&*s, unregisterAndReturnError: _]
        }
    };
    r.is_ok()
}

// ---- delegate ----

#[derive(Default)]
struct Ivars {
    status_item: OnceCell<Retained<NSStatusItem>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; no Drop impl.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "EMSAppDelegate"]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _n: &NSNotification) {
            self.setup();
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _n: &NSNotification) {
            with_model(|m| m.restore_all());
        }
    }

    unsafe impl NSMenuDelegate for Delegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.rebuild(menu);
        }
    }

    impl Delegate {
        #[unsafe(method(toggle:))]
        fn toggle(&self, sender: &NSSwitch) {
            let id = sender.tag() as DisplayId;
            let on = sender.state() == NSControlStateValueOn;
            let name = LAST_LIST.with(|l| l.borrow().iter().find(|m| m.id == id).and_then(|m| m.name.clone()));
            match with_model(|m| m.user_set(id, on, name)) {
                Ok(()) => {
                    self.show_message(sender, None);
                    self.refresh_locks(sender);
                }
                Err(e) => {
                    sender.setState(if on { NSControlStateValueOff } else { NSControlStateValueOn });
                    self.show_message(sender, Some(error_text(&e)));
                }
            }
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, sender: &NSMenuItem) {
            let want = !login_enabled();
            if set_login(want) {
                sender.setState(if login_enabled() { NSControlStateValueOn } else { NSControlStateValueOff });
            } else {
                MESSAGE.with(|m| *m.borrow_mut() = Some(i18n::t().login_failed.to_owned()));
            }
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        #[unsafe(method(didWake:))]
        fn did_wake(&self, _n: &NSNotification) {
            with_model(|m| m.set_screens_asleep(false));
            schedule_apply(APPLY_DELAY_MS * 2);
        }

        #[unsafe(method(willSleep:))]
        fn will_sleep(&self, _n: &NSNotification) {
            with_model(|m| m.set_screens_asleep(true));
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars::default());
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }

    fn setup(&self) {
        let mtm = self.mtm();
        let t = i18n::t();

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            let desc = NSString::from_str(t.header);
            let image = ["display.2", "display"]
                .iter()
                .find_map(|n| NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(n), Some(&desc)));
            match image {
                Some(img) => {
                    img.setTemplate(true);
                    button.setImage(Some(&img));
                }
                None => button.setTitle(ns_string!("▭▭")),
            }
            button.setToolTip(Some(&desc));
        }
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        item.setMenu(Some(&menu));
        let _ = self.ivars().status_item.set(item);

        cg::on_reconfigure(on_reconfigure);
        for sig in [libc_sig::SIGTERM, libc_sig::SIGINT, libc_sig::SIGHUP] {
            cg::handle_signal(sig, on_signal);
        }
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: selectors match the methods above; the delegate lives for the whole process.
        unsafe {
            center.addObserver_selector_name_object(self, sel!(willSleep:), Some(NSWorkspaceScreensDidSleepNotification), None);
            center.addObserver_selector_name_object(self, sel!(willSleep:), Some(NSWorkspaceWillSleepNotification), None);
            center.addObserver_selector_name_object(self, sel!(didWake:), Some(NSWorkspaceDidWakeNotification), None);
            center.addObserver_selector_name_object(self, sel!(didWake:), Some(NSWorkspaceScreensDidWakeNotification), None);
        }

        // Same as an event tick: rescue (e.g. restarted after a crash with no screen left),
        // then saved state, with follow-up checks scheduled as needed.
        run_tick();
    }

    fn text_item(&self, title: &str) -> Retained<NSMenuItem> {
        let item = NSMenuItem::new(self.mtm());
        item.setTitle(&NSString::from_str(title));
        item.setEnabled(false);
        item
    }

    fn action_item(&self, title: &str, action: objc2::runtime::Sel, key: &str) -> Retained<NSMenuItem> {
        // SAFETY: action is one of our own selectors and target is self.
        unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            );
            item.setTarget(Some(self));
            item
        }
    }

    fn monitor_item(&self, mon: &Monitor, index: usize, locked: bool) -> Retained<NSMenuItem> {
        let mtm = self.mtm();
        let t = i18n::t();
        let name = mon.name.clone().unwrap_or_else(|| format!("{} {}", t.display, index + 1));

        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, ROW_W, ROW_H));
        // NSMenu stretches item views to the menu width; keep the switch at the right edge.
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);

        let sw = NSSwitch::initWithFrame(NSSwitch::alloc(mtm), rect(0.0, 0.0, 38.0, 22.0));
        sw.setControlSize(NSControlSize::Small);
        sw.sizeToFit();
        let sw_size = sw.frame().size;
        sw.setFrameOrigin(NSPoint::new(ROW_W - ROW_INSET - sw_size.width, ((ROW_H - sw_size.height) / 2.0).round()));
        sw.setState(if mon.enabled { NSControlStateValueOn } else { NSControlStateValueOff });
        sw.setTag(mon.id as isize);
        sw.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        sw.setEnabled(cg::can_toggle() && !locked);
        // SAFETY: target is the long-lived delegate, selector is `toggle:`.
        unsafe {
            sw.setTarget(Some(self));
            sw.setAction(Some(sel!(toggle:)));
        }

        let label = NSTextField::labelWithString(&NSString::from_str(&name), mtm);
        label.setFont(Some(&NSFont::menuFontOfSize(0.0)));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        let h = label.fittingSize().height;
        let label_w = ROW_W - ROW_INSET * 2.0 - sw_size.width - 8.0;
        label.setFrame(rect(ROW_INSET, ((ROW_H - h) / 2.0).round(), label_w, h));
        if !mon.enabled {
            label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        }

        view.addSubview(&label);
        view.addSubview(&sw);

        let item = NSMenuItem::new(mtm);
        item.setView(Some(&view));
        item
    }

    fn rebuild(&self, menu: &NSMenu) {
        let t = i18n::t();
        menu.removeAllItems();

        let list = with_model(|m| m.externals(screen_name));
        menu.addItem(&self.text_item(t.header));
        if list.is_empty() {
            menu.addItem(&self.text_item(t.none));
        }
        let mut any_locked = false;
        for (i, mon) in list.iter().enumerate() {
            let locked = mon.enabled && !with_model(|m| m.can_turn_off(mon.id, &[]));
            any_locked |= locked;
            menu.addItem(&self.monitor_item(mon, i, locked));
        }
        let can_toggle = with_model(|m| m.can_toggle());
        let hint = self.text_item(if can_toggle { t.last_display } else { t.unsupported });
        hint.setTag(HINT_TAG);
        hint.setHidden(can_toggle && !any_locked);
        menu.addItem(&hint);
        let message = self.text_item("");
        message.setTag(MESSAGE_TAG);
        match MESSAGE.with(|m| m.borrow_mut().take()) {
            Some(text) => message.setTitle(&NSString::from_str(&format!("⚠︎ {text}"))),
            None => message.setHidden(true),
        }
        menu.addItem(&message);
        LAST_LIST.with(|l| *l.borrow_mut() = list);

        menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
        if running_from_bundle() {
            let login = self.action_item(t.launch_at_login, sel!(toggleLogin:), "");
            login.setState(if login_enabled() { NSControlStateValueOn } else { NSControlStateValueOff });
            menu.addItem(&login);
        }
        menu.addItem(&self.action_item(t.quit, sel!(quit:), "q"));
        menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
        menu.addItem(&self.text_item(&i18n::footer()));
    }

    /// After a switch changed state, re-evaluate which switches must be locked
    /// (the last active display can't be turned off) without rebuilding the open menu.
    fn refresh_locks(&self, sender: &NSSwitch) {
        let Some(menu) = sender.enclosingMenuItem().and_then(|i| unsafe { i.menu() }) else { return };
        let mut switches: Vec<Retained<NSSwitch>> = Vec::new();
        for item in menu.itemArray().iter() {
            let Some(view) = item.view() else { continue };
            for sub in view.subviews().iter() {
                if let Ok(sw) = sub.downcast::<NSSwitch>() {
                    switches.push(sw);
                }
            }
        }
        // The active list may lag right after a change; the switches show what is on.
        let on_ids: Vec<DisplayId> =
            switches.iter().filter(|s| s.state() == NSControlStateValueOn).map(|s| s.tag() as DisplayId).collect();
        let mut any_locked = false;
        for sw in &switches {
            let id = sw.tag() as DisplayId;
            let locked = on_ids.contains(&id) && !with_model(|m| m.can_turn_off(id, &on_ids));
            any_locked |= locked;
            sw.setEnabled(cg::can_toggle() && !locked);
        }
        if let Some(hint) = menu.itemWithTag(HINT_TAG) {
            hint.setHidden(!any_locked);
        }
    }

    /// Updates the warning line of the open menu.
    fn show_message(&self, sender: &NSSwitch, text: Option<String>) {
        let Some(menu) = sender.enclosingMenuItem().and_then(|i| unsafe { i.menu() }) else { return };
        let Some(item) = menu.itemWithTag(MESSAGE_TAG) else { return };
        match text {
            Some(text) => {
                item.setTitle(&NSString::from_str(&format!("⚠︎ {text}")));
                item.setHidden(false);
            }
            None => item.setHidden(true),
        }
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

mod libc_sig {
    pub const SIGHUP: i32 = 1;
    pub const SIGINT: i32 = 2;
    pub const SIGTERM: i32 = 15;
}

/// (launch time, pid) of a running application; earlier launch wins, pid breaks ties.
fn launch_key(app: &objc2_app_kit::NSRunningApplication) -> (f64, i32) {
    // SAFETY: -launchDate returns NSDate or nil; -processIdentifier returns pid_t.
    unsafe {
        let date: Option<Retained<AnyObject>> = msg_send![app, launchDate];
        let t: f64 = match date {
            Some(d) => msg_send![&*d, timeIntervalSinceReferenceDate],
            None => f64::MAX,
        };
        let pid: i32 = msg_send![app, processIdentifier];
        (t, pid)
    }
}

/// Another copy started before this one (LSMultipleInstancesProhibited covers launches
/// through LaunchServices; this covers running the binary directly).
fn already_running() -> bool {
    let Some(bid) = NSBundle::mainBundle().bundleIdentifier() else { return false };
    let me = launch_key(&objc2_app_kit::NSRunningApplication::currentApplication());
    objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(&bid)
        .iter()
        .any(|a| {
            let k = launch_key(&a);
            k.1 != me.1 && k.1 > 0 && k < me
        })
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("must run on the main thread");
    if already_running() {
        return;
    }
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let delegate = Delegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
    drop(delegate);
}
