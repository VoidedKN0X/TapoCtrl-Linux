// SPDX-License-Identifier: GPL-3.0-only
//! Settings > Export settings / Import settings (SettingsFile.kt): TapoCtrl's settings and the device
//! list (address, name, model, type, MAC and room) as a JSON file you keep. Never the Tapo account and
//! nothing of the app lock. The file format is the Android app's, so files move between the two.
//!
//! An import never makes TapoCtrl less private: "Hide in screenshots" and "Hide in recent apps" can be
//! turned on but not off, and the lock timeout can get shorter but not longer. Devices are added
//! (matched by MAC, then by address); a device you already have only takes its room from the file.
//! Only private addresses are taken, and a camera's certificate never comes from a file.

use serde::{Deserialize, Serialize};

use crate::data::devices::SavedDevice;
use crate::data::prefs::{self, Prefs};
use crate::net::lan;
use crate::tapo::passthrough::saved_protocol;

pub const FORMAT: &str = "tapoctrl-settings";
pub const VERSION: i64 = 1;
pub const MAX_BYTES: u64 = 512 * 1024;
const MAX_DEVICES: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    #[serde(default = "format_default")]
    pub format: String,
    #[serde(default = "version_default")]
    pub version: i64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub app_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub grid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tariff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub currency: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub lock_timeout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hide_screenshots: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hide_recents: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub devices: Option<Vec<FileDevice>>,
}

fn format_default() -> String {
    FORMAT.into()
}
fn version_default() -> i64 {
    VERSION
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct FileDevice {
    pub ip: String,
    pub name: String,
    pub model: String,
    #[serde(rename = "type")]
    pub kind_type: String,
    pub mac: String,
    pub room: String,
    /// "klap" when the device was seen speaking KLAP; only that value is imported (it makes the device
    /// stricter). A file can't mark a device as older firmware.
    pub protocol: String,
}

/// Why a file can't be read: `newer` when it's from a newer version.
#[derive(Debug, PartialEq)]
pub struct FileError {
    pub newer: bool,
}

pub fn export(p: &Prefs, devices: &[SavedDevice], app_version: &str, now: &str) -> String {
    let c = Content {
        format: FORMAT.into(),
        version: VERSION,
        app_version: Some(app_version.into()),
        created_at: Some(now.into()),
        grid: Some(p.grid),
        tariff: Some(p.tariff.clone()),
        currency: Some(p.currency.clone()),
        lock_timeout: Some(p.lock_timeout.clone()),
        hide_screenshots: Some(p.hide_screenshots),
        hide_recents: Some(p.hide_recents),
        devices: Some(
            devices
                .iter()
                .map(|d| FileDevice { ip: d.ip.clone(), name: d.name.clone(), model: d.model.clone(), kind_type: d.kind_type.clone(), mac: d.mac.clone(), room: d.room.clone(), protocol: if d.protocol == saved_protocol::KLAP { saved_protocol::KLAP.into() } else { String::new() } })
                .collect(),
        ),
    };
    serde_json::to_string_pretty(&c).unwrap_or_default()
}

pub fn parse(text: &str) -> Result<Content, FileError> {
    let f: Content = serde_json::from_str(text).map_err(|_| FileError { newer: false })?;
    if f.format != FORMAT {
        return Err(FileError { newer: false });
    }
    if f.version > VERSION {
        return Err(FileError { newer: true });
    }
    if f.version < 1 || f.devices.as_ref().map(Vec::len).unwrap_or(0) > MAX_DEVICES {
        return Err(FileError { newer: false });
    }
    Ok(f)
}

fn rank(t: &str) -> i64 {
    prefs::timeout_secs(t).unwrap_or(i64::MAX)
}

/// The settings after importing `f` over `current`, with the privacy rules above.
pub fn applied(f: &Content, current: &Prefs) -> Prefs {
    let mut p = current.clone();
    if let Some(g) = f.grid {
        p.grid = g;
    }
    if let Some(t) = &f.tariff {
        p.tariff = t.chars().take(12).collect();
    }
    if let Some(c) = &f.currency {
        p.currency = c.chars().take(6).collect();
    }
    if let Some(t) = f.lock_timeout.as_ref().filter(|t| prefs::LOCK_TIMEOUTS.contains(&t.as_str())) {
        if rank(t) <= rank(&current.lock_timeout) {
            p.lock_timeout = t.clone();
        }
    }
    p.hide_screenshots = current.hide_screenshots || f.hide_screenshots == Some(true);
    p.hide_recents = current.hide_recents || f.hide_recents == Some(true);
    p
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(max).collect()
}

fn norm(mac: &str) -> String {
    mac.to_uppercase().replace('-', ":")
}

/// The device list after importing `f`'s devices: (list, added, rooms changed).
pub fn merge(f: &Content, current: &[SavedDevice], mut new_id: impl FnMut() -> String) -> (Vec<SavedDevice>, usize, usize) {
    let mut list = current.to_vec();
    let (mut added, mut rooms) = (0, 0);
    for d in f.devices.iter().flatten() {
        let Some(addr) = lan::parse(d.ip.trim()) else { continue };
        let ip = addr.to_string();
        let mac = clean(&d.mac, 32);
        let room = clean(&d.room, 40);
        if let Some(i) = list.iter().position(|x| (!mac.is_empty() && !x.mac.is_empty() && norm(&x.mac) == norm(&mac)) || x.ip == ip) {
            if !room.is_empty() && list[i].room != room {
                list[i].room = room;
                rooms += 1;
            }
        } else if list.len() < MAX_DEVICES {
            list.push(SavedDevice {
                id: new_id(),
                ip,
                name: clean(&d.name, 64),
                model: clean(&d.model, 32),
                kind_type: clean(&d.kind_type, 48),
                mac,
                room,
                protocol: if d.protocol == saved_protocol::KLAP { saved_protocol::KLAP.into() } else { String::new() },
                ..Default::default()
            });
            added += 1;
        }
    }
    (list, added, rooms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_rules() {
        let p = Prefs { tariff: "0.30".into(), hide_screenshots: true, lock_timeout: "MINUTE_1".into(), ..Default::default() };
        let devs = vec![SavedDevice { id: "a".into(), ip: "192.168.0.10".into(), name: "Lamp".into(), protocol: "passthrough".into(), cert_sha256: "SECRET".into(), ..Default::default() }];
        let text = export(&p, &devs, "1.0.0", "2026-12-14T10:00:00");
        assert!(!text.contains("SECRET") && !text.contains("passthrough"));
        let f = parse(&text).unwrap();
        // Less private settings from a file aren't taken.
        let here = Prefs { hide_screenshots: true, lock_timeout: "IMMEDIATELY".into(), ..Default::default() };
        let mut f2 = f.clone();
        f2.hide_screenshots = Some(false);
        f2.lock_timeout = Some("HOUR_1".into());
        let a = applied(&f2, &here);
        assert!(a.hide_screenshots);
        assert_eq!(a.lock_timeout, "IMMEDIATELY");
        assert_eq!(applied(&f, &Prefs::default()).tariff, "0.30");
        let (list, added, rooms) = merge(&f, &[], || "n".into());
        assert_eq!((list.len(), added, rooms), (1, 1, 0));
        assert!(list[0].cert_sha256.is_empty());
        let mut bad = f.clone();
        bad.devices = Some(vec![FileDevice { ip: "8.8.8.8".into(), ..Default::default() }]);
        assert_eq!(merge(&bad, &[], || "n".into()).1, 0);
        assert_eq!(parse(r#"{"format":"tapoctrl-settings","version":2}"#), Err(FileError { newer: true }));
        assert_eq!(parse(r#"{"format":"other"}"#), Err(FileError { newer: false }));
    }
}
