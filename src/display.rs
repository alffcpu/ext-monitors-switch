//! External displays: listing, safe enable/disable, saved state, rescue.
//!
//! All system access goes through [`Sys`], so the state logic is tested on a fake.

use crate::cg::{self, DisplayId, ToggleError, INVALID};
use crate::state::{self, Ident, Saved};

/// No visible screen must persist this long before the rescue turns displays back on.
const DARK_CONFIRM_MS: u64 = 3_000;
/// A display turned on by the rescue is left alone by the saved state for this long.
const RESCUE_HOLD_MS: u64 = 15_000;
/// At most this many automatic turn-offs of one display per window, then stop until
/// the user flips its switch (protects against on/off loops).
const AUTO_LIMIT: usize = 3;
const AUTO_WINDOW_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    LastDisplay,
    Unsupported,
    Gone,
    Cg(i32),
}

impl From<ToggleError> for Error {
    fn from(e: ToggleError) -> Self {
        match e {
            ToggleError::Unsupported => Error::Unsupported,
            ToggleError::Cg(c) => Error::Cg(c),
        }
    }
}

pub trait Sys {
    /// Connected and enabled, sleeping ones included.
    fn online(&self) -> Vec<DisplayId>;
    /// Drawable right now.
    fn active(&self) -> Vec<DisplayId>;
    /// Every ID WindowServer knows, including disabled, stale and placeholder ones.
    fn all_known(&self) -> Vec<DisplayId>;
    fn is_builtin(&self, d: DisplayId) -> bool;
    fn is_virtual(&self, d: DisplayId) -> bool;
    fn mirrors(&self, d: DisplayId) -> DisplayId;
    fn vms(&self, d: DisplayId) -> (u32, u32, u32);
    fn uuid(&self, d: DisplayId) -> Option<String>;
    fn can_toggle(&self) -> bool;
    fn set_enabled(&mut self, d: DisplayId, on: bool) -> Result<(), ToggleError>;
    fn persist(&mut self, saved: &[Saved]);
    /// Monotonic milliseconds.
    fn now_ms(&self) -> u64;
}

pub struct RealSys;

impl Sys for RealSys {
    fn online(&self) -> Vec<DisplayId> {
        cg::online()
    }
    fn active(&self) -> Vec<DisplayId> {
        cg::active()
    }
    fn all_known(&self) -> Vec<DisplayId> {
        cg::all_known()
    }
    fn is_builtin(&self, d: DisplayId) -> bool {
        cg::is_builtin(d)
    }
    fn is_virtual(&self, d: DisplayId) -> bool {
        cg::is_virtual(d)
    }
    fn mirrors(&self, d: DisplayId) -> DisplayId {
        cg::mirrors(d)
    }
    fn vms(&self, d: DisplayId) -> (u32, u32, u32) {
        cg::vms(d)
    }
    fn uuid(&self, d: DisplayId) -> Option<String> {
        cg::uuid(d)
    }
    fn can_toggle(&self) -> bool {
        cg::can_toggle()
    }
    fn set_enabled(&mut self, d: DisplayId, on: bool) -> Result<(), ToggleError> {
        cg::set_enabled(d, on)
    }
    fn persist(&mut self, saved: &[Saved]) {
        state::save(saved)
    }
    fn now_ms(&self) -> u64 {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub id: DisplayId,
    pub name: Option<String>,
    pub enabled: bool,
}

/// Result of [`Model::rescue`].
#[derive(Debug, PartialEq, Eq)]
pub enum Rescue {
    /// A screen is visible, or nothing is off.
    NotNeeded,
    /// No screen right now; check again before acting.
    Pending,
    /// Displays were turned back on.
    Done,
}

/// Would at least one display the user can see remain if `target` is turned off?
/// Only displays accepted by `counts` are considered; mirrors of `target` never count.
pub fn leaves_a_display(
    active: &[DisplayId],
    target: DisplayId,
    mirrors: impl Fn(DisplayId) -> DisplayId,
    counts: impl Fn(DisplayId) -> bool,
) -> bool {
    active.iter().any(|&d| d != target && mirrors(d) != target && counts(d))
}

/// A display that is off and that this app is responsible for turning back on.
/// Its identity is captured while it is still on, because macOS no longer reports
/// a UUID (or a name) for a disabled display.
struct Off {
    id: DisplayId,
    ident: Ident,
    name: Option<String>,
}

pub struct Model<S: Sys> {
    sys: S,
    saved: Vec<Saved>,
    /// Authoritative list of displays we keep off. An entry goes away only when the
    /// display is drawable again or no longer connected, not because an enumeration
    /// API stopped reporting it.
    off: Vec<Off>,
    /// Automatic turn-off times per display, for the loop limit.
    auto: Vec<(Ident, Vec<u64>)>,
    /// Displays whose automatic turn-off was stopped by the loop limit.
    blocked: Vec<Ident>,
    /// Displays the rescue turned on, and when.
    rescued: Vec<(DisplayId, u64)>,
    dark_since: Option<u64>,
    screens_asleep: bool,
}

impl Model<RealSys> {
    pub fn load() -> Self {
        Model::new(RealSys, state::load())
    }
}

impl<S: Sys> Model<S> {
    pub fn new(sys: S, saved: Vec<Saved>) -> Self {
        Model {
            sys,
            saved,
            off: Vec::new(),
            auto: Vec::new(),
            blocked: Vec::new(),
            rescued: Vec::new(),
            dark_since: None,
            screens_asleep: false,
        }
    }

    pub fn can_toggle(&self) -> bool {
        self.sys.can_toggle()
    }

    /// Screens asleep (system display sleep): the online list is unreliable then.
    pub fn set_screens_asleep(&mut self, asleep: bool) {
        self.screens_asleep = asleep;
        self.dark_since = None;
    }

    fn vendor(&self, d: DisplayId) -> u32 {
        self.sys.vms(d).0
    }

    /// A screen the user can actually see: built-in, or a physical external display.
    fn is_screen(&self, d: DisplayId) -> bool {
        let v = self.vendor(d);
        v != INVALID && (self.sys.is_builtin(d) || (v != 0 && !self.sys.is_virtual(d)))
    }

    fn is_off(&self, d: DisplayId) -> bool {
        self.off.iter().any(|o| o.id == d)
    }

    pub fn ident_of(&self, d: DisplayId) -> Ident {
        let (vendor, model, serial) = self.sys.vms(d);
        Ident { uuid: self.sys.uuid(d).unwrap_or_default(), vendor, model, serial }
    }

    fn vms_ident(&self, d: DisplayId) -> Ident {
        let (vendor, model, serial) = self.sys.vms(d);
        Ident { uuid: String::new(), vendor, model, serial }
    }

    fn saved_match(&self, ident: &Ident) -> Option<&Saved> {
        self.saved.iter().find(|s| s.ident.matches(ident))
    }

    fn recently_rescued(&self, d: DisplayId) -> bool {
        let now = self.sys.now_ms();
        self.rescued.iter().any(|&(id, t)| id == d && now.saturating_sub(t) < RESCUE_HOLD_MS)
    }

    /// Disabled displays that are still connected and not built in, as reported by
    /// WindowServer (placeholder IDs of unused ports have vendor 0).
    fn disabled_present(&self, online: &[DisplayId]) -> Vec<DisplayId> {
        self.sys
            .all_known()
            .into_iter()
            .filter(|&d| {
                let v = self.vendor(d);
                !online.contains(&d) && !self.sys.is_builtin(d) && v != INVALID && v != 0
            })
            .collect()
    }

    /// Drops entries for displays that are drawable again or gone, and adopts disabled
    /// displays that match the saved list (e.g. after the app was killed), so quitting
    /// turns them back on.
    fn sync_off(&mut self) {
        let active = self.sys.active();
        let known = self.sys.all_known();
        let gone = |m: &Self, d: DisplayId| m.vendor(d) == INVALID && !known.contains(&d);
        let keep: Vec<bool> = self.off.iter().map(|o| !active.contains(&o.id) && !gone(self, o.id)).collect();
        let mut it = keep.into_iter();
        self.off.retain(|_| it.next().unwrap_or(false));

        let now = self.sys.now_ms();
        self.rescued.retain(|&(_, t)| now.saturating_sub(t) < RESCUE_HOLD_MS);
        for d in self.disabled_present(&self.sys.online()) {
            if self.is_off(d) || self.recently_rescued(d) {
                continue;
            }
            if let Some(s) = self.saved_match(&self.vms_ident(d)) {
                let off = Off { id: d, ident: s.ident.clone(), name: Some(s.name.clone()).filter(|n| !n.is_empty()) };
                self.off.push(off);
            }
        }
    }

    /// Connected external displays, enabled ones first.
    /// `screen_name` resolves the name of an enabled display (NSScreen).
    pub fn externals(&mut self, screen_name: impl Fn(DisplayId) -> Option<String>) -> Vec<Monitor> {
        self.sync_off();
        let online = self.sys.online();
        let mut out: Vec<Monitor> = online
            .iter()
            .filter(|&&d| !self.sys.is_builtin(d) && !self.is_off(d))
            .map(|&d| Monitor { id: d, name: screen_name(d), enabled: true })
            .collect();
        let mut disabled: Vec<DisplayId> = self.off.iter().map(|o| o.id).collect();
        for d in self.disabled_present(&online) {
            if !disabled.contains(&d) {
                disabled.push(d);
            }
        }
        for d in disabled {
            let name = self.off.iter().find(|o| o.id == d).and_then(|o| o.name.clone());
            out.push(Monitor { id: d, name, enabled: false });
        }
        out
    }

    /// Can `target` be turned off without leaving the Mac without a visible screen?
    /// `also_on` lists displays known to be on even if the active list hasn't caught up.
    pub fn can_turn_off(&self, target: DisplayId, also_on: &[DisplayId]) -> bool {
        let mut active = self.sys.active();
        for &d in also_on {
            if !active.contains(&d) {
                active.push(d);
            }
        }
        leaves_a_display(&active, target, |d| self.sys.mirrors(d), |d| !self.is_off(d) && self.is_screen(d))
    }

    fn disable(&mut self, d: DisplayId, name: Option<String>) -> Result<(), Error> {
        if !self.sys.can_toggle() {
            return Err(Error::Unsupported);
        }
        if self.is_off(d) {
            return Ok(());
        }
        if self.vendor(d) == INVALID {
            return Err(Error::Gone);
        }
        if !self.sys.online().contains(&d) {
            // Turned off by something else: take it over, keep the best identity we have.
            let ident = self.saved_match(&self.vms_ident(d)).map(|s| s.ident.clone()).unwrap_or_else(|| self.vms_ident(d));
            self.off.push(Off { id: d, ident, name });
            return Ok(());
        }
        if !self.can_turn_off(d, &[]) {
            return Err(Error::LastDisplay);
        }
        let ident = self.ident_of(d);
        self.sys.set_enabled(d, false)?;
        self.off.push(Off { id: d, ident, name });
        Ok(())
    }

    fn enable(&mut self, d: DisplayId) -> Result<(), Error> {
        let r = self.sys.set_enabled(d, true).map_err(Error::from);
        if r.is_ok() || self.vendor(d) == INVALID {
            self.off.retain(|o| o.id != d);
        }
        r
    }

    fn unblock(&mut self, ident: &Ident) {
        self.blocked.retain(|b| !b.matches(ident));
        self.auto.retain(|(i, _)| !i.matches(ident));
    }

    /// The user flipped a switch. Saved state follows the actual result.
    pub fn user_set(&mut self, d: DisplayId, on: bool, name: Option<String>) -> Result<(), Error> {
        if on {
            let mut ident = match self.off.iter().find(|o| o.id == d) {
                Some(o) => o.ident.clone(),
                None => self.vms_ident(d),
            };
            self.enable(d)?;
            // Reconfiguration events are handled later on the main queue, so forgetting the
            // display after enabling it cannot race with re-applying the saved state.
            // Once on, the UUID is authoritative (an adopted identity may belong to a twin).
            if let Some(u) = self.sys.uuid(d) {
                ident.uuid = u;
            }
            self.unblock(&ident);
            self.saved.retain(|s| !s.ident.matches(&ident));
            self.sys.persist(&self.saved);
            Ok(())
        } else {
            self.disable(d, name.clone())?;
            let ident = self.off.iter().find(|o| o.id == d).map(|o| o.ident.clone()).unwrap_or_else(|| self.ident_of(d));
            let name = name.or_else(|| self.saved_match(&ident).map(|s| s.name.clone())).unwrap_or_default();
            self.unblock(&ident);
            self.saved.retain(|s| !s.ident.matches(&ident));
            self.saved.push(Saved { ident, name });
            self.sys.persist(&self.saved);
            Ok(())
        }
    }

    /// If no visible screen is left (the remaining display was unplugged, switched away
    /// on a KVM, ...) for [`DARK_CONFIRM_MS`], turn every disabled display back on.
    /// Saved state is kept, so they go off again once another screen returns.
    pub fn rescue(&mut self) -> Rescue {
        self.sync_off();
        if self.screens_asleep {
            self.dark_since = None;
            return Rescue::NotNeeded;
        }
        let online = self.sys.online();
        let disabled = self.disabled_present(&online);
        let lit = online.iter().any(|&d| !self.is_off(d) && self.is_screen(d));
        if lit || (self.off.is_empty() && disabled.is_empty()) {
            self.dark_since = None;
            return Rescue::NotNeeded;
        }
        let now = self.sys.now_ms();
        match self.dark_since {
            None => {
                self.dark_since = Some(now);
                return Rescue::Pending;
            }
            Some(t) if now.saturating_sub(t) < DARK_CONFIRM_MS => return Rescue::Pending,
            Some(_) => {}
        }
        self.dark_since = None;
        let mut ids: Vec<DisplayId> = self.off.iter().map(|o| o.id).collect();
        for d in disabled {
            if !ids.contains(&d) {
                ids.push(d);
            }
        }
        for d in ids {
            let _ = self.enable(d);
            self.rescued.retain(|&(id, _)| id != d);
            self.rescued.push((d, now));
        }
        Rescue::Done
    }

    /// Turns off every connected display the user saved as off.
    /// Returns how many were left on by the last-display guard.
    pub fn apply_saved(&mut self, screen_name: impl Fn(DisplayId) -> Option<String>) -> usize {
        self.sync_off();
        if self.saved.is_empty() {
            return 0;
        }
        let now = self.sys.now_ms();
        let mut skipped = 0;
        for d in self.sys.online() {
            if self.sys.is_builtin(d) || self.is_off(d) || self.recently_rescued(d) {
                continue;
            }
            let ident = self.ident_of(d);
            let Some(saved_name) = self.saved_match(&ident).map(|s| s.name.clone()) else { continue };
            if self.blocked.iter().any(|b| b.matches(&ident)) {
                continue;
            }
            let pos = match self.auto.iter().position(|(i, _)| i.matches(&ident)) {
                Some(p) => p,
                None => {
                    self.auto.push((ident.clone(), Vec::new()));
                    self.auto.len() - 1
                }
            };
            self.auto[pos].1.retain(|&t| now.saturating_sub(t) < AUTO_WINDOW_MS);
            if self.auto[pos].1.len() >= AUTO_LIMIT {
                self.blocked.push(ident);
                continue;
            }
            let name = screen_name(d).or(Some(saved_name).filter(|n| !n.is_empty()));
            match self.disable(d, name) {
                Ok(()) => self.auto[pos].1.push(now),
                Err(Error::LastDisplay) => skipped += 1,
                Err(_) => {}
            }
        }
        skipped
    }

    /// Turns back on everything this app turned off (on quit). Saved state is kept.
    pub fn restore_all(&mut self) {
        self.sync_off();
        let ids: Vec<DisplayId> = self.off.iter().map(|o| o.id).collect();
        for d in ids {
            let _ = self.enable(d);
        }
    }
}

/// Recovery path: enable every connected external display that is currently off,
/// whoever turned it off. Returns (enabled, failed).
pub fn enable_all_present() -> (usize, usize) {
    let m = Model::new(RealSys, Vec::new());
    let online = cg::online();
    let (mut ok, mut bad) = (0, 0);
    for d in m.disabled_present(&online) {
        match cg::set_enabled(d, true) {
            Ok(()) => ok += 1,
            Err(_) => bad += 1,
        }
    }
    (ok, bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Disp {
        id: DisplayId,
        builtin: bool,
        virt: bool,
        vms: (u32, u32, u32),
        uuid: &'static str,
        connected: bool,
        enabled: bool,
        asleep: bool,
    }

    fn ext(id: DisplayId, uuid: &'static str, serial: u32) -> Disp {
        Disp { id, builtin: false, virt: false, vms: (4268, 100, serial), uuid, connected: true, enabled: true, asleep: false }
    }

    #[derive(Default)]
    struct Fake {
        d: Vec<Disp>,
        persisted: Vec<Saved>,
        fail_enable: bool,
        no_symbol: bool,
        /// Older macOS: a disabled display stays in the online list.
        disabled_stays_online: bool,
        /// Disabled displays still reported as active (stale list).
        disabled_stays_active: bool,
        /// Enabled displays not yet reported as active (lagging list).
        not_yet_active: Vec<DisplayId>,
        /// The disable call "succeeds" but the display stays on.
        disable_noop: bool,
        calls: usize,
        now: u64,
    }

    impl Fake {
        fn get(&self, id: DisplayId) -> Option<&Disp> {
            self.d.iter().find(|x| x.id == id)
        }
        fn get_mut(&mut self, id: DisplayId) -> &mut Disp {
            self.d.iter_mut().find(|x| x.id == id).unwrap()
        }
    }

    impl Sys for Fake {
        fn online(&self) -> Vec<DisplayId> {
            let stays = self.disabled_stays_online;
            self.d.iter().filter(|x| x.connected && (x.enabled || stays)).map(|x| x.id).collect()
        }
        fn active(&self) -> Vec<DisplayId> {
            let stale = self.disabled_stays_active;
            self.d
                .iter()
                .filter(|x| x.connected && (x.enabled || stale) && !x.asleep && !self.not_yet_active.contains(&x.id))
                .map(|x| x.id)
                .collect()
        }
        fn all_known(&self) -> Vec<DisplayId> {
            let mut v: Vec<_> = self.d.iter().filter(|x| x.connected).map(|x| x.id).collect();
            v.push(90); // placeholder of an unused port
            v
        }
        fn is_builtin(&self, d: DisplayId) -> bool {
            self.get(d).is_some_and(|x| x.builtin)
        }
        fn is_virtual(&self, d: DisplayId) -> bool {
            self.get(d).is_some_and(|x| x.virt)
        }
        fn mirrors(&self, _d: DisplayId) -> DisplayId {
            0
        }
        fn vms(&self, d: DisplayId) -> (u32, u32, u32) {
            match self.get(d) {
                Some(x) if x.connected => x.vms,
                Some(_) => (INVALID, INVALID, INVALID),
                None if d == 90 => (0, 0, 0),
                None => (INVALID, INVALID, INVALID),
            }
        }
        fn uuid(&self, d: DisplayId) -> Option<String> {
            self.get(d).filter(|x| x.connected && x.enabled).map(|x| x.uuid.to_owned())
        }
        fn can_toggle(&self) -> bool {
            !self.no_symbol
        }
        fn set_enabled(&mut self, d: DisplayId, on: bool) -> Result<(), ToggleError> {
            self.calls += 1;
            if on && self.fail_enable {
                return Err(ToggleError::Cg(1000));
            }
            let noop = !on && self.disable_noop;
            match self.d.iter_mut().find(|x| x.id == d && x.connected) {
                Some(x) => {
                    if !noop {
                        x.enabled = on;
                    }
                    Ok(())
                }
                None => Err(ToggleError::Cg(1001)),
            }
        }
        fn persist(&mut self, saved: &[Saved]) {
            self.persisted = saved.to_vec();
        }
        fn now_ms(&self) -> u64 {
            self.now
        }
    }

    fn model(d: Vec<Disp>) -> Model<Fake> {
        Model::new(Fake { d, ..Default::default() }, Vec::new())
    }

    fn restart(m: &mut Model<Fake>) -> Model<Fake> {
        let fake = std::mem::take(&mut m.sys);
        let saved = fake.persisted.clone();
        Model::new(fake, saved)
    }

    fn on(m: &Model<Fake>, id: DisplayId) -> bool {
        m.sys.get(id).unwrap().enabled
    }

    fn rescue_now(m: &mut Model<Fake>) -> Rescue {
        assert_eq!(m.rescue(), Rescue::Pending);
        m.sys.now += DARK_CONFIRM_MS;
        m.rescue()
    }

    #[test]
    fn guard_predicate() {
        assert!(!leaves_a_display(&[4], 4, |_| 0, |_| true));
        assert!(leaves_a_display(&[4, 6], 6, |_| 0, |_| true));
        assert!(!leaves_a_display(&[4, 6], 6, |_| 0, |d| d != 4));
        // 6 mirrors 4: turning 4 off must not count 6.
        assert!(!leaves_a_display(&[4, 6], 4, |d| if d == 6 { 4 } else { 0 }, |_| true));
    }

    #[test]
    fn single_display_cannot_be_turned_off() {
        let mut m = model(vec![ext(4, "A", 1)]);
        assert_eq!(m.user_set(4, false, None), Err(Error::LastDisplay));
        assert!(on(&m, 4));
        assert!(m.sys.persisted.is_empty());
        assert!(!m.can_turn_off(4, &[]));
    }

    #[test]
    fn virtual_display_does_not_count_as_remaining() {
        let mut v = ext(6, "V", 9);
        v.virt = true;
        let mut m = model(vec![ext(4, "A", 1), v]);
        assert_eq!(m.user_set(4, false, None), Err(Error::LastDisplay));
        assert!(m.user_set(6, false, None).is_ok());
        assert!(on(&m, 4) && !on(&m, 6));
    }

    #[test]
    fn builtin_counts_as_remaining() {
        let mut b = ext(1, "B", 0);
        b.builtin = true;
        let mut m = model(vec![b, ext(4, "A", 1)]);
        assert!(m.user_set(4, false, Some("Dell".into())).is_ok());
        assert_eq!(m.sys.persisted.len(), 1);
        assert_eq!(m.sys.persisted[0].name, "Dell");
        assert_eq!(m.sys.persisted[0].ident.uuid, "A");
    }

    #[test]
    fn stale_active_list_still_counts_off_display_as_gone() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.sys.disabled_stays_active = true;
        m.user_set(4, false, None).unwrap();
        // A is reported active but it is off: B is the last screen.
        assert!(!m.can_turn_off(5, &[]));
        assert_eq!(m.user_set(5, false, None), Err(Error::LastDisplay));
    }

    #[test]
    fn lagging_active_list_after_enable_is_covered_by_also_on() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.sys.not_yet_active = vec![4];
        m.user_set(4, true, None).unwrap();
        assert!(!m.can_turn_off(5, &[]));
        assert!(m.can_turn_off(5, &[4, 5]));
    }

    #[test]
    fn two_saved_without_third_keeps_one_on() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2), ext(6, "C", 3)]);
        m.user_set(4, false, None).unwrap();
        m.user_set(5, false, None).unwrap();
        let saved = m.sys.persisted.clone();
        let mut m = Model::new(Fake { d: vec![ext(4, "A", 1), ext(5, "B", 2)], ..Default::default() }, saved);
        assert_eq!(m.apply_saved(|_| None), 1);
        assert_eq!(m.sys.online().len(), 1);
    }

    #[test]
    fn rescue_when_remaining_screen_disappears() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.sys.get_mut(5).connected = false; // B unplugged / KVM switched
        assert_eq!(rescue_now(&mut m), Rescue::Done);
        assert!(on(&m, 4));
        assert_eq!(m.sys.persisted.len(), 1, "saved state survives the rescue");
        // B comes back (new ID) after the hold time: A goes off again.
        m.sys.d.push(ext(7, "B", 2));
        m.sys.now += RESCUE_HOLD_MS;
        assert_eq!(m.apply_saved(|_| None), 0);
        assert!(!on(&m, 4));
    }

    #[test]
    fn rescue_waits_for_confirmation() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.sys.get_mut(5).connected = false;
        assert_eq!(m.rescue(), Rescue::Pending);
        m.sys.now += DARK_CONFIRM_MS - 1;
        assert_eq!(m.rescue(), Rescue::Pending);
        // B is back before the confirmation: nothing happens.
        m.sys.get_mut(5).connected = true;
        assert_eq!(m.rescue(), Rescue::NotNeeded);
        assert!(!on(&m, 4));
    }

    #[test]
    fn rescue_not_while_screens_asleep() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.set_screens_asleep(true);
        m.sys.get_mut(5).connected = false; // deep-sleeping monitor drops off the bus
        m.sys.now += 60_000;
        assert_eq!(m.rescue(), Rescue::NotNeeded);
        assert!(!on(&m, 4));
    }

    #[test]
    fn display_sleep_does_not_trigger_rescue() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.sys.get_mut(5).asleep = true;
        assert_eq!(m.rescue(), Rescue::NotNeeded);
        assert!(!on(&m, 4));
    }

    #[test]
    fn rescue_ignores_virtual_leftovers_and_turns_on_foreign_disabled() {
        let mut v = ext(6, "V", 9);
        v.virt = true;
        let mut foreign = ext(7, "F", 7);
        foreign.enabled = false; // turned off by another tool, not in saved
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2), v, foreign]);
        m.user_set(4, false, None).unwrap();
        m.sys.get_mut(5).connected = false;
        assert_eq!(rescue_now(&mut m), Rescue::Done);
        assert!(on(&m, 4) && on(&m, 7));
    }

    #[test]
    fn rescued_display_is_not_turned_off_again_immediately() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.sys.get_mut(5).connected = false;
        rescue_now(&mut m);
        m.sys.get_mut(5).connected = true; // flaky dock: B is back at once
        m.sys.now += 1_000;
        let calls = m.sys.calls;
        m.apply_saved(|_| None);
        assert_eq!(m.sys.calls, calls);
        assert!(on(&m, 4));
    }

    #[test]
    fn auto_turn_off_loop_is_limited() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        // The display keeps coming back on (another tool, changed API...).
        m.sys.disable_noop = true;
        for _ in 0..10 {
            m.sys.get_mut(4).enabled = true;
            m.off.clear();
            m.sys.now += 2_000;
            m.apply_saved(|_| None);
        }
        assert_eq!(m.sys.calls, 1 + AUTO_LIMIT);
        // The user flipping the switch lifts the block.
        m.sys.disable_noop = false;
        m.user_set(4, false, None).unwrap();
        assert!(!on(&m, 4));
    }

    #[test]
    fn older_macos_disabled_display_stays_online() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.sys.disabled_stays_online = true;
        m.user_set(4, false, Some("Dell".into())).unwrap();
        let list = m.externals(|_| None);
        assert_eq!(list.iter().find(|x| x.id == 4).map(|x| x.enabled), Some(false));
        assert_eq!(list.iter().filter(|x| x.id == 4).count(), 1);
        let calls = m.sys.calls;
        for _ in 0..5 {
            m.apply_saved(|_| None);
        }
        assert_eq!(m.sys.calls, calls, "no repeated transactions");
        m.restore_all();
        assert!(on(&m, 4));
    }

    #[test]
    fn restart_adopts_displays_left_off_and_quit_restores_them() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, Some("Dell".into())).unwrap();
        let mut m = restart(&mut m);
        let list = m.externals(|_| None);
        assert_eq!(list.iter().find(|x| x.id == 4).map(|x| (x.enabled, x.name.clone())), Some((false, Some("Dell".into()))));
        m.restore_all();
        assert!(on(&m, 4));
    }

    #[test]
    fn unplugged_display_leaves_the_off_list() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.sys.get_mut(4).connected = false;
        let ids: Vec<_> = m.externals(|_| None).into_iter().map(|x| x.id).collect();
        assert_eq!(ids, vec![5]);
        assert!(m.off.is_empty());
    }

    #[test]
    fn turning_off_an_unplugged_display_fails_and_saves_nothing() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.sys.get_mut(4).connected = false;
        assert_eq!(m.user_set(4, false, None), Err(Error::Gone));
        assert!(m.sys.persisted.is_empty());
    }

    #[test]
    fn placeholders_are_not_listed() {
        let mut m = model(vec![ext(4, "A", 1)]);
        let ids: Vec<_> = m.externals(|_| None).into_iter().map(|x| x.id).collect();
        assert_eq!(ids, vec![4]);
    }

    #[test]
    fn failed_enable_keeps_saved_state() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.sys.fail_enable = true;
        assert_eq!(m.user_set(4, true, None), Err(Error::Cg(1000)));
        assert_eq!(m.sys.persisted.len(), 1);
        assert!(!on(&m, 4));
    }

    #[test]
    fn enabling_one_twin_forgets_only_that_twin() {
        let mut m = model(vec![ext(4, "T1", 7), ext(5, "T2", 7), ext(6, "C", 3)]);
        m.user_set(4, false, None).unwrap();
        m.user_set(5, false, None).unwrap();
        let mut m = restart(&mut m);
        m.externals(|_| None);
        m.user_set(5, true, None).unwrap();
        assert_eq!(m.sys.persisted.len(), 1);
        assert_eq!(m.sys.persisted[0].ident.uuid, "T1");
    }

    #[test]
    fn turning_off_twice_keeps_uuid() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, None).unwrap();
        m.user_set(4, false, None).unwrap();
        assert_eq!(m.sys.persisted.len(), 1);
        assert_eq!(m.sys.persisted[0].ident.uuid, "A");
    }

    #[test]
    fn missing_private_symbol_is_reported() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.sys.no_symbol = true;
        assert_eq!(m.user_set(4, false, None), Err(Error::Unsupported));
    }

    #[test]
    fn apply_uses_saved_name_when_screen_name_unknown() {
        let mut m = model(vec![ext(4, "A", 1), ext(5, "B", 2)]);
        m.user_set(4, false, Some("Dell".into())).unwrap();
        m.user_set(4, true, None).unwrap();
        m.user_set(4, false, Some("Dell".into())).unwrap();
        m.restore_all();
        let mut m = restart(&mut m);
        m.apply_saved(|_| None);
        let list = m.externals(|_| None);
        assert_eq!(list.iter().find(|x| x.id == 4).and_then(|x| x.name.clone()), Some("Dell".into()));
    }
}
