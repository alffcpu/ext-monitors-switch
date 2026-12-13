//! Persistent list of displays the user turned off (NSUserDefaults).

use objc2_foundation::{NSArray, NSString, NSUserDefaults};

const KEY: &str = "disabledDisplays";

/// How a display is recognised across reconnects and reboots.
/// The UUID is authoritative; vendor/model/serial is the fallback for the moments
/// when macOS cannot give a UUID (it is not available while a display is disabled).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    pub uuid: String,
    pub vendor: u32,
    pub model: u32,
    pub serial: u32,
}

impl Ident {
    pub fn matches(&self, other: &Ident) -> bool {
        if !self.uuid.is_empty() && !other.uuid.is_empty() {
            return self.uuid.eq_ignore_ascii_case(&other.uuid);
        }
        self.vendor == other.vendor && self.model == other.model && self.serial == other.serial
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub ident: Ident,
    pub name: String,
}

impl Saved {
    /// `uuid \t vendor \t model \t serial \t name`
    pub fn encode(&self) -> String {
        let name: String = self.name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let i = &self.ident;
        format!("{}\t{}\t{}\t{}\t{}", i.uuid, i.vendor, i.model, i.serial, name)
    }

    pub fn decode(s: &str) -> Option<Saved> {
        let mut p = s.splitn(5, '\t');
        let uuid = p.next()?.to_owned();
        let vendor = p.next()?.parse().ok()?;
        let model = p.next()?.parse().ok()?;
        let serial = p.next()?.parse().ok()?;
        let name = p.next().unwrap_or("").to_owned();
        Some(Saved { ident: Ident { uuid, vendor, model, serial }, name })
    }
}

pub fn load() -> Vec<Saved> {
    let d = NSUserDefaults::standardUserDefaults();
    let Some(arr) = d.stringArrayForKey(&NSString::from_str(KEY)) else {
        return Vec::new();
    };
    arr.iter().filter_map(|s| Saved::decode(&s.to_string())).collect()
}

pub fn save(list: &[Saved]) {
    let strings: Vec<_> = list.iter().map(|s| NSString::from_str(&s.encode())).collect();
    let arr = NSArray::from_retained_slice(&strings);
    let d = NSUserDefaults::standardUserDefaults();
    // SAFETY: an NSArray of NSString is a valid property-list value.
    unsafe { d.setObject_forKey(Some(&arr), &NSString::from_str(KEY)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(uuid: &str, v: u32, m: u32, s: u32) -> Ident {
        Ident { uuid: uuid.into(), vendor: v, model: m, serial: s }
    }

    #[test]
    fn roundtrip() {
        let s = Saved { ident: id("E27C96C6-C5C2-4B50-8693-4B8DF0620862", 4268, 17258, 909194572), name: "DELL U2723QE".into() };
        assert_eq!(Saved::decode(&s.encode()), Some(s));
    }

    #[test]
    fn control_chars_in_name_do_not_break_format() {
        let s = Saved { ident: id("", 1, 2, 3), name: "a\tb\nc".into() };
        let d = Saved::decode(&s.encode()).unwrap();
        assert_eq!(d.name, "a b c");
        assert_eq!(d.ident, s.ident);
    }

    #[test]
    fn decode_rejects_garbage() {
        assert_eq!(Saved::decode(""), None);
        assert_eq!(Saved::decode("u\tx\t1\t2\tn"), None);
        assert!(Saved::decode("u\t1\t2\t3").is_some()); // name optional
    }

    #[test]
    fn uuid_wins_when_both_known() {
        assert!(id("abc", 1, 1, 1).matches(&id("ABC", 9, 9, 9)));
        assert!(!id("abc", 1, 1, 1).matches(&id("def", 1, 1, 1)));
    }

    #[test]
    fn falls_back_to_vms_without_uuid() {
        assert!(id("abc", 1, 2, 3).matches(&id("", 1, 2, 3)));
        assert!(!id("abc", 1, 2, 3).matches(&id("", 1, 2, 4)));
    }
}
