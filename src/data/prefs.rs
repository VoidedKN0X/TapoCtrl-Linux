// SPDX-License-Identifier: GPL-3.0-only
//! The app's settings (AppSettings.kt): a JSON file in ~/.config/tapoctrl. Nothing secret: the account
//! is in account.rs, the device list in devices.rs, the lock's keys in lock.rs.

use std::cell::RefCell;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// "SYSTEM", "LIGHT", "DARK" or "BLACK".
    pub theme: String,
    /// "Colour from wallpaper" (on by default since Ctrl Island): the tones come from the phone's accent
    /// colour instead of TapoCtrl's mint. A new key, so the old switch (off by default before) doesn't
    /// carry over.
    pub wallpaper_colour: bool,
    /// Solid panels instead of glass.
    pub reduce_transparency: bool,
    /// Devices as a two-column grid (true) or a list.
    pub grid: bool,
    /// Electricity price per kWh as typed ("0.28"); blank means no cost estimate.
    pub tariff: String,
    /// Currency shown with the cost, such as "€" or "CHF".
    pub currency: String,
    /// App lock: "IMMEDIATELY", "MINUTE_1", "MINUTES_5", "MINUTES_15", "HOUR_1" or "RESTART".
    pub lock_timeout: String,
    /// "Hide in screenshots". Kept for the settings file; Phosh can't hide windows.
    pub hide_screenshots: bool,
    /// "Hide in recent apps". Kept for the settings file; Phosh can't hide windows.
    pub hide_recents: bool,
    /// The last range typed under "Scan a network range"; blank when none.
    pub scan_range: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "SYSTEM".into(),
            wallpaper_colour: true,
            reduce_transparency: false,
            grid: true,
            tariff: String::new(),
            currency: "€".into(),
            lock_timeout: "IMMEDIATELY".into(),
            hide_screenshots: false,
            hide_recents: false,
            scan_range: String::new(),
        }
    }
}

pub const LOCK_TIMEOUTS: [&str; 6] = ["IMMEDIATELY", "MINUTE_1", "MINUTES_5", "MINUTES_15", "HOUR_1", "RESTART"];

/// Seconds for a lock timeout name; None = only after a restart.
pub fn timeout_secs(name: &str) -> Option<i64> {
    match name {
        "MINUTE_1" => Some(60),
        "MINUTES_5" => Some(300),
        "MINUTES_15" => Some(900),
        "HOUR_1" => Some(3600),
        "RESTART" => None,
        _ => Some(0),
    }
}

impl Prefs {
    pub fn lock_timeout_secs(&self) -> Option<i64> {
        timeout_secs(&self.lock_timeout)
    }
    /// The tariff as a number, or None when it's blank or not a number.
    pub fn tariff_per_kwh(&self) -> Option<f64> {
        price(&self.tariff)
    }
    pub fn theme_key(&self) -> &'static str {
        match self.theme.as_str() {
            "LIGHT" => "light",
            "DARK" => "dark",
            "BLACK" => "black",
            _ => "system",
        }
    }
    fn clamp(mut self) -> Self {
        self.tariff = self.tariff.chars().take(12).collect();
        self.currency = self.currency.chars().take(6).collect();
        self.scan_range = self.scan_range.chars().take(24).collect();
        if !LOCK_TIMEOUTS.contains(&self.lock_timeout.as_str()) {
            self.lock_timeout = "IMMEDIATELY".into();
        }
        self
    }
}

pub fn dir() -> PathBuf {
    gtk::glib::user_config_dir().join("tapoctrl")
}

/// The account and the device list (Android's noBackupFilesDir / DataStore).
pub fn data_dir() -> PathBuf {
    gtk::glib::user_data_dir().join("tapoctrl")
}

pub fn path() -> PathBuf {
    dir().join("settings.json")
}

thread_local! {
    static CACHE: RefCell<Option<Prefs>> = const { RefCell::new(None) };
    static WATCHERS: RefCell<Vec<(gtk::glib::WeakRef<gtk::Widget>, std::rc::Weak<dyn Fn(&Prefs)>)>> = const { RefCell::new(Vec::new()) };
}

pub fn load() -> Prefs {
    if let Some(p) = CACHE.try_with(|c| c.borrow().clone()).ok().flatten() {
        return p;
    }
    let p = read();
    let _ = CACHE.try_with(|c| c.replace(Some(p.clone())));
    p
}

pub fn read() -> Prefs {
    crate::intact::load::<Prefs>(&path()).clamp()
}

/// Writes `bytes` to `path` safely (intact.rs): a new file, synced, renamed over the old one, not over one
/// that couldn't be read.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
        }
    }
    crate::intact::write(path, bytes)
}

pub fn save(p: &Prefs) {
    crate::saved::json(p, |b| write_atomic(&path(), b));
    let _ = CACHE.try_with(|c| c.replace(Some(p.clone())));
    let list: Vec<_> = WATCHERS
        .try_with(|w| {
            let mut w = w.borrow_mut();
            w.retain(|(r, f)| r.upgrade().is_some() && f.strong_count() > 0);
            w.iter().filter_map(|(_, f)| f.upgrade()).collect()
        })
        .unwrap_or_default();
    for f in list {
        f(p);
    }
}

/// Changes the settings with `f` and saves them.
pub fn update(f: impl FnOnce(&mut Prefs)) -> Prefs {
    let mut p = load();
    f(&mut p);
    let p = p.clamp();
    save(&p);
    p
}

/// Calls `f` after every change while `owner` lives.
pub fn watch(owner: &impl gtk::prelude::IsA<gtk::Widget>, f: impl Fn(&Prefs) + 'static) {
    use gtk::prelude::*;
    let w = owner.upcast_ref::<gtk::Widget>().downgrade();
    WATCHERS.with(|v| v.borrow_mut().push((w, crate::ui::release::tie(owner, std::rc::Rc::new(f) as std::rc::Rc<dyn Fn(&Prefs)>))));
}

/// A price per kWh as it's typed, with a point or a comma; None when the text is no number, or none for a price.
pub fn price(text: &str) -> Option<f64> {
    let text = text.trim();
    if !text.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return None;
    }
    text.replace(',', ".").parse::<f64>().ok().filter(|v| *v < 1000.0)
}

#[cfg(test)]
mod price_tests {
    #[test]
    fn a_price_is_what_was_typed_or_none() {
        assert_eq!(super::price("0,30"), Some(0.3));
        assert_eq!(super::price(" 0.285 "), Some(0.285));
        for wrong in ["", "x", "0,3x", "1.2.3", "-1", "1000", "1e2", "inf", "."] {
            assert_eq!(super::price(wrong), None, "{wrong}");
        }
    }
}
