// SPDX-License-Identifier: GPL-3.0-only
//! Settings (SettingsScreen.kt, SettingsFileGroup.kt), opened from the You page: the Tapo account and
//! Home's layout, the electricity price and currency, appearance, privacy and security (the app lock),
//! and the settings file (export and import; never the account).

use std::rc::Rc;

use adw::prelude::*;

use crate::data::{account, devices, lock, prefs, settings_file};
use crate::i18n::{f, p, t};
use crate::rt;
use crate::ui::lock as lock_ui;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

const CURRENCIES: [&str; 13] = ["€", "$", "£", "CHF", "kr", "zł", "Kč", "Ft", "¥", "₹", "R$", "A$", "C$"];

pub fn open(win: &Window) {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let fill: Rc<dyn Fn()> = {
        let (holder, win) = (holder.clone(), win.clone());
        Rc::new(move || {
            widgets::clear_box(&holder);
            holder.append(&content(&win));
        })
    };
    fill();
    let (page, _) = widgets::page(t("Settings"), &widgets::scroll(&holder));
    page.set_tag(Some("settings"));
    // The lock or the account may have changed on another page: shown as they are now.
    let f2 = fill.clone();
    page.connect_showing(move |_| f2());
    win.push(&page);
}

fn lock_label(v: &str) -> &'static str {
    match v {
        "MINUTE_1" => t("After 1 minute away"),
        "MINUTES_5" => t("After 5 minutes away"),
        "MINUTES_15" => t("After 15 minutes away"),
        "HOUR_1" => t("After 1 hour away"),
        "RESTART" => t("Only when the app restarts"),
        _ => t("As soon as you leave the app"),
    }
}

fn content(win: &Window) -> gtk::Box {
    let body = widgets::column();
    let s = prefs::load();

    let g = Group::new(Some(t("Devices")));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Tapo account"), Some(if account::saved() { t("Saved on this phone") } else { t("Not entered yet") }), Some("dialog-password-symbolic"), move || crate::ui::account::open(&w)));
    g.add(&widgets::choice_row(win, t("Home layout"), Some("view-grid-symbolic"), vec![(true, t("Grid").to_string()), (false, t("List").to_string())], s.grid, |v| {
        prefs::update(|p| p.grid = v);
    }));
    body.append(&g.root);

    let g = Group::new(Some(t("Energy"))).with_footer(t("Used to estimate what plugs that measure energy (such as the P110 and P115) cost today and this month."));
    let price_text = || {
        let s = prefs::load();
        match s.tariff_per_kwh() {
            Some(_) => f("{a0} {a1} per kWh", &[("a0", &s.tariff), ("a1", &s.currency)]),
            None => t("Not set").to_string(),
        }
    };
    let w = win.clone();
    let price_row = Rc::new(gtk::glib::WeakRef::<adw::ActionRow>::new());
    let shown = {
        let row = price_row.clone();
        move || {
            if let Some(r) = row.upgrade() {
                r.set_subtitle(&gtk::glib::markup_escape_text(&price_text()));
            }
        }
    };
    let now = shown.clone();
    let r = widgets::nav_row(t("Electricity price"), Some(&price_text()), Some("tapo-chart-symbolic"), move || {
        let now = now.clone();
        let s = prefs::load();
        widgets::ask_text(&w, t("Electricity price"), None, &f("Price per kWh in {a0}", &[("a0", &s.currency)]), &s.tariff, t("Save"), |v| v.trim().is_empty() || prefs::price(v).is_some(), move |v| {
            prefs::update(|p| p.tariff = v.trim().to_string());
            now();
        });
    });
    price_row.set(Some(&r));
    g.add(&r);
    let mut opts: Vec<(String, String)> = CURRENCIES.iter().map(|c| (c.to_string(), c.to_string())).collect();
    if !CURRENCIES.contains(&s.currency.as_str()) {
        opts.insert(0, (s.currency.clone(), s.currency.clone()));
    }
    g.add(&widgets::choice_row(win, t("Currency"), None, opts, s.currency.clone(), move |v| {
        prefs::update(|p| p.currency = v);
        shown();
    }));
    body.append(&g.root);

    let g = Group::new(Some(t("Appearance")));
    g.add(&widgets::choice_row(
        win,
        t("Theme"),
        Some("weather-clear-night-symbolic"),
        vec![("SYSTEM".to_string(), t("Follow system").to_string()), ("LIGHT".into(), t("theme|Light").into()), ("DARK".into(), t("Dark").into()), ("BLACK".into(), t("Pure black").into())],
        s.theme.clone(),
        |v| {
            let p = prefs::update(|p| p.theme = v.clone());
            crate::theme::apply(p.theme_key());
        },
    ));
    g.add(&widgets::switch_row(t("Colour from wallpaper"), Some(t("Use your wallpaper's colour as the accent instead of this app's own")), None, s.wallpaper_colour, |on| {
        let p = prefs::update(|p| p.wallpaper_colour = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    g.add(&widgets::switch_row(t("Reduce transparency"), Some(t("Solid panels instead of glass, nothing blurred")), None, s.reduce_transparency, |on| {
        let p = prefs::update(|p| p.reduce_transparency = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    body.append(&g.root);

    body.append(&privacy_group(win, &s));
    body.append(&file_group(win));
    body
}

/// Privacy and security: the shared Ctrl series app lock, then the two Hide switches.
fn privacy_group(win: &Window, s: &prefs::Prefs) -> gtk::Box {
    let lock_on = lock::enabled();
    let g = Group::new(Some(t("Privacy and security"))).with_footer(t("TapoCtrl only talks to devices on your home network. It never contacts TP-Link or any other server, and has no analytics or tracking."));
    let w = win.clone();
    let sw = widgets::switch_row(t("App lock"), Some(t("Ask for an app PIN (and optionally your fingerprint) when opening TapoCtrl.")), Some("system-lock-screen-symbolic"), lock_on, move |on| {
        if on == lock::enabled() {
            return;
        }
        lock_ui::pin_request(&w, if on { lock_ui::Request::Enable } else { lock_ui::Request::Disable }, || {});
    });
    g.add(&sw);
    sw.connect_map(|r| r.set_active(lock::enabled()));
    if lock_on {
        let w = win.clone();
        g.add(&widgets::nav_row(t("Change app PIN"), Some(&f("At least {a0} digits, separate from your phone's PIN", &[("a0", &lock::PIN_MIN)])), Some("dialog-password-symbolic"), move || lock_ui::pin_request(&w, lock_ui::Request::Change, || {})));
        let w = win.clone();
        let bio = widgets::switch_row(t("Unlock with fingerprint"), Some(t("Your fingerprint, checked by the phone itself. The PIN is still needed after a restart and every 72 hours.")), Some("auth-fingerprint-symbolic"), lock::biometric_enabled(), move |on| {
            if on == lock::biometric_enabled() {
                return;
            }
            if !on {
                lock::disable_biometric();
                return;
            }
            let w2 = w.clone();
            lock_ui::turn_on_finger(&w, move |_| {
                // (Settings was built again when the PIN page closed: this once more, with the switch as it is.)
                if let Some(p) = w2.nav().visible_page() {
                    p.emit_by_name::<()>("showing", &[]);
                }
            });
        });
        bio.connect_map(|r| r.set_active(lock::biometric_enabled()));
        g.add(&bio);
        let b2 = bio.clone();
        rt::spawn_local(async move {
            if !crate::data::fprint::available().await && !lock::biometric_enabled() {
                b2.set_subtitle(t("Set up a fingerprint on this phone first"));
            }
        });
        g.add(&widgets::choice_row(win, t("Lock again"), Some("alarm-symbolic"), prefs::LOCK_TIMEOUTS.iter().map(|v| (v.to_string(), lock_label(v).to_string())).collect(), s.lock_timeout.clone(), |v| {
            prefs::update(|p| p.lock_timeout = v);
        }));
    }
    // Phosh can't keep an app out of screenshots or the app switcher; the switches are kept for the
    // settings file and say so.
    g.add(&widgets::switch_row(t("Hide in screenshots"), Some(&format!("{}\n{}", t("Screenshots and screen recordings show a blank screen"), t("Not possible on Phosh"))), Some("view-conceal-symbolic"), s.hide_screenshots, |on| {
        prefs::update(|p| p.hide_screenshots = on);
    }));
    g.add(&widgets::switch_row(t("Hide in recent apps"), Some(&format!("{}\n{}", t("The recent apps view shows a blank card instead of the app"), t("Not possible on Phosh"))), Some("view-dual-symbolic"), s.hide_recents, |on| {
        prefs::update(|p| p.hide_recents = on);
    }));
    g.root
}

fn on_off(v: bool) -> &'static str {
    if v { t("setting|On") } else { t("setting|Off") }
}

fn grid_list(v: bool) -> &'static str {
    if v { t("Grid") } else { t("List") }
}

/// What importing `f` would change, one line each.
fn changes(f2: &settings_file::Content) -> Vec<String> {
    let now = prefs::load();
    let after = settings_file::applied(f2, &now);
    let ch = |what: &str, a: &str, b: &str| f("{a0}: {a1} → {a2}", &[("a0", &what), ("a1", &a), ("a2", &b)]);
    let dash = |s: &str| if s.trim().is_empty() { "–".to_string() } else { s.to_string() };
    let mut out = vec![];
    if after.grid != now.grid {
        out.push(ch(t("Home layout"), grid_list(now.grid), grid_list(after.grid)));
    }
    if after.tariff != now.tariff {
        out.push(ch(t("Electricity price"), &dash(&now.tariff), &dash(&after.tariff)));
    }
    if after.currency != now.currency {
        out.push(ch(t("Currency"), &now.currency, &after.currency));
    }
    if after.lock_timeout != now.lock_timeout {
        out.push(ch(t("Lock again"), lock_label(&now.lock_timeout), lock_label(&after.lock_timeout)));
    }
    if after.hide_screenshots != now.hide_screenshots {
        out.push(ch(t("Hide in screenshots"), on_off(now.hide_screenshots), on_off(after.hide_screenshots)));
    }
    if after.hide_recents != now.hide_recents {
        out.push(ch(t("Hide in recent apps"), on_off(now.hide_recents), on_off(after.hide_recents)));
    }
    let (_, added, rooms) = settings_file::merge(f2, &devices::devices(), String::new);
    if added > 0 {
        out.push(p("{a0} device added to your list", "{a0} devices added to your list", added as i64, &[("a0", &added)]));
    }
    if rooms > 0 {
        out.push(p("Room changed for {a0} device", "Rooms changed for {a0} devices", rooms as i64, &[("a0", &rooms)]));
    }
    out
}

/// Export settings / Import settings: a JSON file with the settings and the device list.
fn file_group(win: &Window) -> gtk::Box {
    let g = Group::new(Some(t("Settings file"))).with_footer(t("The file holds TapoCtrl's settings and your device list (addresses, names, models, MAC addresses and rooms), never your Tapo account and nothing of the app lock. It isn't encrypted, so keep it somewhere private. Importing adds devices you don't have yet and takes rooms from the file; it can turn on Hide in screenshots and Hide in recent apps and shorten the lock time, but never turns them off or makes the lock wait longer."));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Export settings"), Some(t("Save settings and device list to a file you choose")), Some("document-save-symbolic"), move || {
        // (The list is empty then, which it isn't: a file without your devices would say nothing about it.)
        if devices::unreadable() || !devices::loaded() {
            widgets::message(&w, t("Nothing was exported"), t("Your device list can't be opened right now, so it would be missing in the file. Try again in a moment; if this keeps happening, restart the phone."));
            return;
        }
        let day = gtk::glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d").ok()).map(|s| s.to_string()).unwrap_or_default();
        let d = gtk::FileDialog::builder().title(t("Export settings")).initial_name(format!("tapoctrl-settings-{day}.json")).build();
        lock_ui::expect_return();
        let w2 = w.clone();
        d.save(Some(w.widget()), gtk::gio::Cancellable::NONE, move |r| {
            let Ok(file) = r else { return };
            let now = gtk::glib::DateTime::now_local().ok().and_then(|d| d.format_iso8601().ok()).map(|s| s.to_string()).unwrap_or_default();
            let text = settings_file::export(&prefs::load(), &devices::devices(), env!("CARGO_PKG_VERSION"), &now);
            let ok = file.path().is_some_and(|p| crate::data::save_as::write(&p, text.as_bytes()).is_ok());
            w2.toast(if ok { t("Settings exported") } else { t("Couldn't save the file") });
        });
    }));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Import settings"), Some(t("Read them from a TapoCtrl settings file")), Some("document-open-symbolic"), move || {
        let d = gtk::FileDialog::builder().title(t("Import settings")).build();
        lock_ui::expect_return();
        let w2 = w.clone();
        d.open(Some(w.widget()), gtk::gio::Cancellable::NONE, move |r| {
            let Ok(file) = r else { return };
            let text = file.path().and_then(|p| {
                if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX) > settings_file::MAX_BYTES {
                    return None;
                }
                std::fs::read_to_string(p).ok()
            });
            let parsed = match text {
                Some(t2) => settings_file::parse(&t2),
                None => Err(settings_file::FileError { newer: false }),
            };
            let f2 = match parsed {
                Ok(v) => v,
                Err(e) => {
                    w2.toast(if e.newer { t("That file is from a newer version of TapoCtrl. Update TapoCtrl first.") } else { t("That isn't a TapoCtrl settings file") });
                    return;
                }
            };
            let list = changes(&f2);
            if list.is_empty() {
                widgets::message(&w2, t("Import settings?"), t("This file has the same settings and devices as TapoCtrl has now (or only settings an import may not change). Nothing to replace."));
                return;
            }
            let created: String = f2.created_at.clone().unwrap_or_else(|| "?".into()).chars().take(10).collect();
            let w3 = w2.clone();
            widgets::confirm(&w2, t("Import settings?"), Some(&f("From a file made on {a0}. This will change:\n\n{a1}", &[("a0", &created), ("a1", &list.join("\n"))])), t("Import"), false, move || {
                let p = prefs::update(|p| *p = settings_file::applied(&f2, p));
                crate::theme::apply(p.theme_key());
                let saved = f2.devices.as_ref().is_none_or(|d| d.is_empty()) || devices::save(|l| settings_file::merge(&f2, &l, devices::new_id).0);
                // (Not saved: that is said already.)
                if saved {
                    w3.toast(t("Settings imported"));
                }
                if let Some(page) = w3.nav().find_page("settings") {
                    page.emit_by_name::<()>("showing", &[]);
                }
            });
        });
    }));
    g.root
}
