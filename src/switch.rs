//! On/off switch drawn by hand. NSSwitch only shows the accent colour in a key window,
//! and a menu never is one, so "on" looked almost like "off". This one fills its track
//! with the accent colour when on and the standard grey when off.

use std::cell::{Cell, RefCell};

use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibilityCheckBoxRole, NSAccessibilitySwitchSubrole, NSApplication, NSBezierPath, NSColor,
    NSEvent, NSGraphicsContext, NSResponder, NSShadow, NSView,
};
use objc2_foundation::{MainThreadMarker, NSCopying, NSNumber, NSObject, NSPoint, NSRect, NSSize, NSString};

pub const WIDTH: f64 = 38.0;
pub const HEIGHT: f64 = 22.0;
const INSET: f64 = 2.0;

#[derive(Default)]
pub struct Ivars {
    on: Cell<bool>,
    enabled: Cell<bool>,
    id: Cell<u32>,
    label: RefCell<String>,
    target: RefCell<Weak<AnyObject>>,
    action: Cell<Option<Sel>>,
}

define_class!(
    // SAFETY: NSView subclass without Drop; drawing and events only on the main thread.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "EMSSwitch"]
    #[ivars = Ivars]
    pub struct Switch;

    impl Switch {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.press();
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // ---- accessibility: behaves like a standard switch ----

        #[unsafe(method(isAccessibilityElement))]
        fn ax_is_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn ax_role(&self) -> Retained<NSString> {
            // SAFETY: AppKit constant.
            unsafe { NSAccessibilityCheckBoxRole }.copy()
        }

        #[unsafe(method_id(accessibilitySubrole))]
        fn ax_subrole(&self) -> Retained<NSString> {
            // SAFETY: AppKit constant.
            unsafe { NSAccessibilitySwitchSubrole }.copy()
        }

        #[unsafe(method_id(accessibilityValue))]
        fn ax_value(&self) -> Retained<NSNumber> {
            NSNumber::new_i32(i32::from(self.ivars().on.get()))
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn ax_label(&self) -> Retained<NSString> {
            NSString::from_str(&self.ivars().label.borrow())
        }

        #[unsafe(method(isAccessibilityEnabled))]
        fn ax_enabled(&self) -> bool {
            self.ivars().enabled.get()
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn ax_press(&self) -> bool {
            self.press()
        }
    }
);

impl Switch {
    pub fn new(mtm: MainThreadMarker, origin: NSPoint, id: u32, on: bool, label: &str) -> Retained<Self> {
        let ivars = Ivars::default();
        ivars.on.set(on);
        ivars.enabled.set(true);
        ivars.id.set(id);
        *ivars.label.borrow_mut() = label.to_owned();
        let this = Self::alloc(mtm).set_ivars(ivars);
        let frame = NSRect::new(origin, NSSize::new(WIDTH, HEIGHT));
        // SAFETY: NSView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub fn id(&self) -> u32 {
        self.ivars().id.get()
    }

    pub fn is_on(&self) -> bool {
        self.ivars().on.get()
    }

    pub fn set_on(&self, on: bool) {
        self.ivars().on.set(on);
        self.setNeedsDisplay(true);
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.ivars().enabled.set(enabled);
        self.setNeedsDisplay(true);
    }

    /// `action` is sent to `target` (weakly held) with this switch as the sender.
    pub fn set_action(&self, target: &AnyObject, action: Sel) {
        *self.ivars().target.borrow_mut() = Weak::from(target);
        self.ivars().action.set(Some(action));
    }

    /// Flips the state and notifies the target, which may flip it back on failure.
    fn press(&self) -> bool {
        if !self.ivars().enabled.get() {
            return false;
        }
        self.set_on(!self.is_on());
        let target = self.ivars().target.borrow().load();
        if let (Some(target), Some(action)) = (target, self.ivars().action.get()) {
            let app = NSApplication::sharedApplication(self.mtm());
            // SAFETY: the target implements `action` taking one object argument.
            unsafe { app.sendAction_to_from(action, Some(&target), Some(self)) };
        }
        true
    }

    fn draw(&self) {
        let on = self.is_on();
        let alpha = if self.ivars().enabled.get() { 1.0 } else { 0.45 };
        let track = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, HEIGHT));
        let r = HEIGHT / 2.0;

        let fill = if on { NSColor::controlAccentColor() } else { NSColor::quaternaryLabelColor() };
        fill.colorWithAlphaComponent(fill.alphaComponent() * alpha).setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(track, r, r).fill();

        let d = HEIGHT - INSET * 2.0;
        let x = if on { WIDTH - INSET - d } else { INSET };
        let knob = NSRect::new(NSPoint::new(x, INSET), NSSize::new(d, d));
        NSGraphicsContext::saveGraphicsState_class();
        let shadow = NSShadow::new();
        shadow.setShadowColor(Some(&NSColor::colorWithWhite_alpha(0.0, 0.3 * alpha)));
        shadow.setShadowOffset(NSSize::new(0.0, -0.5));
        shadow.setShadowBlurRadius(1.5);
        shadow.set();
        NSColor::colorWithWhite_alpha(1.0, alpha).setFill();
        NSBezierPath::bezierPathWithOvalInRect(knob).fill();
        NSGraphicsContext::restoreGraphicsState_class();
    }
}
