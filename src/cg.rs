//! Thin FFI over CoreGraphics, the private display-enable call and libdispatch.
//! Everything here is a direct, allocation-free wrapper.

use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

pub type DisplayId = u32;
type CGError = i32;
type ConfigRef = *mut c_void;

/// `CGDisplayVendorNumber` & co. return this for an ID that is no longer connected.
pub const INVALID: u32 = 0xFFFF_FFFF;
const K_CG_CONFIGURE_FOR_SESSION: u32 = 1;
const MAX_DISPLAYS: usize = 32;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetOnlineDisplayList(max: u32, displays: *mut DisplayId, count: *mut u32) -> CGError;
    fn CGGetActiveDisplayList(max: u32, displays: *mut DisplayId, count: *mut u32) -> CGError;
    fn CGDisplayIsBuiltin(d: DisplayId) -> i32;
    fn CGDisplayMirrorsDisplay(d: DisplayId) -> DisplayId;
    fn CGDisplayVendorNumber(d: DisplayId) -> u32;
    fn CGDisplayModelNumber(d: DisplayId) -> u32;
    fn CGDisplaySerialNumber(d: DisplayId) -> u32;
    fn CGBeginDisplayConfiguration(cfg: *mut ConfigRef) -> CGError;
    fn CGCompleteDisplayConfiguration(cfg: ConfigRef, option: u32) -> CGError;
    fn CGCancelDisplayConfiguration(cfg: ConfigRef) -> CGError;
    fn CGDisplayRegisterReconfigurationCallback(
        cb: extern "C" fn(DisplayId, u32, *mut c_void),
        user: *mut c_void,
    ) -> CGError;
}

#[link(name = "ColorSync", kind = "framework")]
extern "C" {
    fn CGDisplayCreateUUIDFromDisplayID(d: DisplayId) -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFUUIDCreateString(alloc: *const c_void, uuid: *const c_void) -> *const c_void;
    fn CFStringGetCString(s: *const c_void, buf: *mut c_char, len: isize, enc: u32) -> u8;
    fn CFRelease(p: *const c_void);
    fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, enc: u32) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFGetTypeID(p: *const c_void) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(b: *const c_void) -> u8;
}

const UTF8: u32 = 0x0800_0100;

extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
}

type ConfigureEnabledFn = unsafe extern "C" fn(ConfigRef, DisplayId, bool) -> CGError;
type DisplayListFn = unsafe extern "C" fn(u32, *mut DisplayId, *mut u32) -> CGError;

fn private_sym(name: &CStr) -> *mut c_void {
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    // SAFETY: dlsym with a valid NUL-terminated name is always safe to call.
    unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) }
}

fn configure_enabled() -> Option<ConfigureEnabledFn> {
    static F: OnceLock<Option<ConfigureEnabledFn>> = OnceLock::new();
    *F.get_or_init(|| {
        let p = private_sym(c"CGSConfigureDisplayEnabled");
        // SAFETY: symbol has the signature used by every known caller (see PLAN.md).
        (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, ConfigureEnabledFn>(p) })
    })
}

fn private_display_list() -> Option<DisplayListFn> {
    static F: OnceLock<Option<DisplayListFn>> = OnceLock::new();
    *F.get_or_init(|| {
        let p = private_sym(c"CGSGetDisplayList");
        // SAFETY: same signature as CGGetOnlineDisplayList.
        (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, DisplayListFn>(p) })
    })
}

/// True when the private enable/disable call is available on this macOS.
pub fn can_toggle() -> bool {
    // The display list is needed to find displays again once they are off.
    configure_enabled().is_some() && private_display_list().is_some()
}

fn list_with(f: unsafe extern "C" fn(u32, *mut DisplayId, *mut u32) -> CGError) -> Vec<DisplayId> {
    let mut buf = [0u32; MAX_DISPLAYS];
    let mut n = 0u32;
    // SAFETY: buffer has MAX_DISPLAYS slots and we pass that size.
    let err = unsafe { f(MAX_DISPLAYS as u32, buf.as_mut_ptr(), &mut n) };
    if err != 0 {
        return Vec::new();
    }
    buf[..(n as usize).min(MAX_DISPLAYS)].to_vec()
}

/// Displays that are connected and enabled (includes mirrored and sleeping ones).
pub fn online() -> Vec<DisplayId> {
    list_with(CGGetOnlineDisplayList)
}

/// Displays that are drawable right now.
pub fn active() -> Vec<DisplayId> {
    list_with(CGGetActiveDisplayList)
}

/// Every ID WindowServer knows, including disabled ones and stale IDs of unplugged
/// displays (filter those with [`is_present`]). Empty if the private symbol is gone.
pub fn all_known() -> Vec<DisplayId> {
    private_display_list().map(list_with).unwrap_or_default()
}

pub fn is_builtin(d: DisplayId) -> bool {
    // SAFETY: plain query on an integer ID.
    unsafe { CGDisplayIsBuiltin(d) > 0 } // returns -1 for an unknown ID
}

pub fn mirrors(d: DisplayId) -> DisplayId {
    // SAFETY: plain query.
    unsafe { CGDisplayMirrorsDisplay(d) }
}

/// (vendor, model, serial). Readable for disabled displays; all `INVALID` once unplugged.
pub fn vms(d: DisplayId) -> (u32, u32, u32) {
    // SAFETY: plain queries.
    unsafe { (CGDisplayVendorNumber(d), CGDisplayModelNumber(d), CGDisplaySerialNumber(d)) }
}

/// Still physically connected (enabled or disabled). For IDs already known to be real.
pub fn is_present(d: DisplayId) -> bool {
    vms(d).0 != INVALID
}

/// Stable UUID string. Only available while the display is enabled.
pub fn uuid(d: DisplayId) -> Option<String> {
    // SAFETY: Create/Copy rule: we release what we create; buffer length is passed.
    unsafe {
        let u = CGDisplayCreateUUIDFromDisplayID(d);
        if u.is_null() {
            return None;
        }
        let s = CFUUIDCreateString(std::ptr::null(), u);
        CFRelease(u);
        if s.is_null() {
            return None;
        }
        let mut buf = [0 as c_char; 64];
        let ok = CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as isize, UTF8);
        CFRelease(s);
        (ok != 0).then(|| CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ToggleError {
    Unsupported,
    Cg(i32),
}

/// Enables or disables a display for the current login session.
pub fn set_enabled(d: DisplayId, on: bool) -> Result<(), ToggleError> {
    let f = configure_enabled().ok_or(ToggleError::Unsupported)?;
    let mut cfg: ConfigRef = std::ptr::null_mut();
    // SAFETY: standard Begin/…/Complete-or-Cancel transaction.
    unsafe {
        let e = CGBeginDisplayConfiguration(&mut cfg);
        if e != 0 {
            return Err(ToggleError::Cg(e));
        }
        let e = f(cfg, d, on);
        if e != 0 {
            CGCancelDisplayConfiguration(cfg);
            return Err(ToggleError::Cg(e));
        }
        match CGCompleteDisplayConfiguration(cfg, K_CG_CONFIGURE_FOR_SESSION) {
            0 => Ok(()),
            e => Err(ToggleError::Cg(e)),
        }
    }
}

pub fn on_reconfigure(cb: extern "C" fn(DisplayId, u32, *mut c_void)) {
    // SAFETY: callback is a plain fn with 'static lifetime.
    unsafe {
        CGDisplayRegisterReconfigurationCallback(cb, std::ptr::null_mut());
    }
}

pub const FLAG_BEGIN: u32 = 1 << 0;

// ---- libdispatch (main queue timers and signal sources, no blocks needed) ----

#[repr(C)]
pub struct DispatchObject {
    _p: [u8; 0],
}

extern "C" {
    static _dispatch_main_q: DispatchObject;
    static _dispatch_source_type_signal: DispatchObject;
    fn dispatch_time(when: u64, delta: i64) -> u64;
    fn dispatch_after_f(when: u64, q: *const DispatchObject, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn dispatch_source_create(t: *const DispatchObject, handle: usize, mask: usize, q: *const DispatchObject) -> *mut DispatchObject;
    fn dispatch_source_set_event_handler_f(s: *mut DispatchObject, f: extern "C" fn(*mut c_void));
    fn dispatch_resume(o: *mut DispatchObject);
    fn signal(sig: i32, handler: usize) -> usize;
}

/// Runs `f(ctx)` on the main queue after `ms` milliseconds.
pub fn after_ms(ms: u64, ctx: usize, f: extern "C" fn(*mut c_void)) {
    // SAFETY: main queue is a static object; ctx is an opaque integer, never dereferenced.
    unsafe {
        let when = dispatch_time(0, (ms * 1_000_000) as i64);
        dispatch_after_f(when, &_dispatch_main_q, ctx as *mut c_void, f);
    }
}

/// Delivers `sig` to `f` on the main queue instead of an async signal handler.
pub fn handle_signal(sig: i32, f: extern "C" fn(*mut c_void)) {
    const SIG_IGN: usize = 1;
    // SAFETY: the source is intentionally leaked; it lives for the whole process.
    unsafe {
        signal(sig, SIG_IGN);
        let s = dispatch_source_create(&_dispatch_source_type_signal, sig as usize, 0, &_dispatch_main_q);
        if !s.is_null() {
            dispatch_source_set_event_handler_f(s, f);
            dispatch_resume(s);
        }
    }
}

// ---- virtual / AirPlay detection (CoreDisplay, private) ----

type InfoDictFn = unsafe extern "C" fn(DisplayId) -> *const c_void;

fn core_display_info() -> Option<InfoDictFn> {
    static F: OnceLock<Option<InfoDictFn>> = OnceLock::new();
    *F.get_or_init(|| {
        const RTLD_LAZY: i32 = 1;
        // SAFETY: dlopen/dlsym with valid C strings; CoreDisplay is a system framework.
        let p = unsafe {
            let h = dlopen(c"/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay".as_ptr(), RTLD_LAZY);
            if h.is_null() {
                return None;
            }
            dlsym(h, c"CoreDisplay_DisplayCreateInfoDictionary".as_ptr())
        };
        // SAFETY: returns a +1 CFDictionaryRef for a display ID (used by MonitorControl & co.).
        (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, InfoDictFn>(p) })
    })
}

/// Virtual (CGVirtualDisplay, dummy, Screen Sharing) or AirPlay display: not a screen the
/// user can be sure to see, so it never counts as "a display that remains".
/// Unknown (symbol missing) is reported as not virtual.
pub fn is_virtual(d: DisplayId) -> bool {
    let Some(f) = core_display_info() else { return false };
    // SAFETY: Create rule for the dictionary and the key strings; values are borrowed.
    unsafe {
        let dict = f(d);
        if dict.is_null() {
            return false;
        }
        let flag = |key: &CStr| -> bool {
            let k = CFStringCreateWithCString(std::ptr::null(), key.as_ptr(), UTF8);
            if k.is_null() {
                return false;
            }
            let v = CFDictionaryGetValue(dict, k);
            CFRelease(k);
            !v.is_null() && CFGetTypeID(v) == CFBooleanGetTypeID() && CFBooleanGetValue(v) != 0
        };
        let r = flag(c"kCGDisplayIsVirtualDevice") || flag(c"kCGDisplayIsAirPlay");
        CFRelease(dict);
        r
    }
}
