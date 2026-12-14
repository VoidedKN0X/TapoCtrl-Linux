// SPDX-License-Identifier: GPL-3.0-only
//! Firmware update, done by the device itself (FirmwareScreen.kt): get_latest_fw asks the device whether
//! TP-Link has a newer version; fw_download (no parameters) tells it to fetch and install that signed
//! firmware. TapoCtrl never passes a download address and never handles the firmware file. Progress
//! comes from get_fw_download_state, then the page waits for the device to restart and answer again.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::data::devices;
use crate::i18n::{f, t};
use crate::rt;
use crate::tapo::TapoError;
use crate::tapo::model::FirmwareInfo;
use crate::ui::util::error_message;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

#[derive(Clone)]
enum Fw {
    Idle,
    Checking,
    UpToDate,
    Available(FirmwareInfo),
    /// phase 0 downloading, 1 installing, 2 restarting
    Installing(u8, Option<i64>),
    Done(Option<String>, bool),
    Failed(String),
}

struct Screen {
    win: Window,
    id: String,
    state: RefCell<Fw>,
    holder: gtk::Box,
    inhibit: RefCell<Option<u32>>,
}

fn check(s: &Rc<Screen>) {
    s.state.replace(Fw::Checking);
    render(s);
    let s = s.clone();
    rt::spawn_local(async move {
        let r = devices::latest_firmware(&s.id).await;
        s.state.replace(match r {
            Ok(f) if f.need_upgrade => Fw::Available(f),
            Ok(_) => Fw::UpToDate,
            Err(e) => Fw::Failed(error_message(&e)),
        });
        render(&s);
    });
}

fn set(s: &Rc<Screen>, f: Fw) {
    s.state.replace(f);
    render(s);
}

fn install(s: &Rc<Screen>) {
    let before = devices::state(&s.id).and_then(|st| st.info.and_then(|i| i.fw_version));
    set(s, Fw::Installing(0, Some(0)));
    // Keep the screen on while the update runs, so you can watch it finish.
    if let Some(app) = s.win.widget().application() {
        let cookie = app.inhibit(Some(s.win.widget()), gtk::ApplicationInhibitFlags::IDLE | gtk::ApplicationInhibitFlags::SUSPEND, Some(t("Installing…")));
        s.inhibit.replace(Some(cookie));
    }
    let s = s.clone();
    rt::spawn_local(async move {
        if let Err(e) = devices::start_firmware_download(&s.id).await {
            set(&s, Fw::Failed(error_message(&e)));
            uninhibit(&s);
            return;
        }
        let mut went_away = false;
        let deadline = glib::monotonic_time() + 15 * 60 * 1_000_000;
        while glib::monotonic_time() < deadline {
            glib::timeout_future_seconds(2).await;
            if !went_away {
                match devices::download_state(&s.id).await {
                    Ok(d) => {
                        let p = d.progress;
                        set(&s, Fw::Installing(if p.is_some_and(|p| p >= 100) { 1 } else { 0 }, p));
                        continue;
                    }
                    Err(TapoError::DeviceError(..)) => {
                        set(&s, Fw::Installing(1, None));
                        continue;
                    }
                    Err(_) => {
                        // No answer: it's flashing or restarting.
                        went_away = true;
                        set(&s, Fw::Installing(2, None));
                    }
                }
            }
            if let Some(info) = devices::probe_info(&s.id).await {
                devices::refresh(&s.id).await;
                let changed = info.fw_version != before;
                set(&s, Fw::Done(info.fw_version, changed));
                uninhibit(&s);
                return;
            }
        }
        set(&s, Fw::Failed(t("The device hasn't answered for 15 minutes. Check that it's plugged in, then open it again.").into()));
        uninhibit(&s);
    });
}

fn uninhibit(s: &Rc<Screen>) {
    if let (Some(c), Some(app)) = (s.inhibit.take(), s.win.widget().application()) {
        app.uninhibit(c);
    }
}

fn ok_card(text: &str) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    let img = gtk::Image::from_icon_name("object-select-symbolic");
    img.add_css_class("accent-text");
    b.append(&img);
    b.append(&widgets::text(text, &[]));
    widgets::card(&b, None)
}

fn render(s: &Rc<Screen>) {
    widgets::clear_box(&s.holder);
    let current = devices::state(&s.id).and_then(|st| st.info.and_then(|i| i.fw_version));
    let g = Group::new(None).with_footer(t("The device asks TP-Link itself whether there's a newer version and downloads TP-Link's signed firmware on its own. TapoCtrl only tells it to check and to install; it never handles the firmware file."));
    g.add(&widgets::row(t("Installed version"), Some(current.as_deref().unwrap_or(t("Unknown"))), Some("software-update-available-symbolic")));
    s.holder.append(&g.root);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
    b.set_margin_start(20);
    b.set_margin_end(20);
    b.set_margin_top(10);
    let state = s.state.borrow().clone();
    let check_btn = |label: &str| {
        let s2 = s.clone();
        widgets::cta(label, Some("edit-find-symbolic"), move |_| check(&s2))
    };
    match state {
        Fw::Idle => b.append(&check_btn(t("Check for update"))),
        Fw::Checking => {
            let c = widgets::cta(t("Checking…"), None, |_| {});
            c.set_sensitive(false);
            b.append(&c);
        }
        Fw::UpToDate => {
            b.append(&ok_card(t("This device is up to date.")));
            b.append(&check_btn(t("Check again")));
        }
        Fw::Available(fw) => {
            let c = gtk::Box::new(gtk::Orientation::Vertical, 6);
            c.append(&widgets::label(t("New version")));
            c.append(&gtk::Label::builder().label(fw.version.clone().unwrap_or_else(|| t("Unknown").into())).xalign(0.0).wrap(true).css_classes(["title-3"]).build());
            if let Some(d) = &fw.release_date {
                c.append(&gtk::Label::builder().label(d).xalign(0.0).css_classes(["meta"]).build());
            }
            let notes = widgets::text(fw.notes.as_deref().unwrap_or(t("TP-Link gave no release notes for this version.")), &[]);
            notes.set_margin_top(8);
            c.append(&notes);
            let card = widgets::card(&c, None);
            card.set_margin_start(0);
            card.set_margin_end(0);
            b.append(&card);
            let (s2, v) = (s.clone(), fw.version.clone().unwrap_or_default());
            b.append(&widgets::cta(t("Install update"), Some("software-update-available-symbolic"), move |_| {
                let s3 = s2.clone();
                widgets::confirm(&s2.win, t("Install the update?"), Some(&f("The device downloads version {a0} from TP-Link and restarts. While it restarts, a plug briefly cuts power to whatever is plugged into it, and a bulb goes off for a moment. It may take a few minutes. Don't unplug it.", &[("a0", &v)])), t("Install update"), false, move || install(&s3));
            }));
        }
        Fw::Installing(phase, progress) => {
            let c = gtk::Box::new(gtk::Orientation::Vertical, 8);
            c.append(&gtk::Label::builder().label(match phase {
                0 => t("Downloading…"),
                1 => t("Installing…"),
                _ => t("Restarting…"),
            }).xalign(0.0).css_classes(["card-title"]).build());
            match (phase, progress) {
                (0, Some(p)) => {
                    c.append(&gtk::Label::builder().label(format!("{p} %")).xalign(0.0).css_classes(["meta"]).build());
                    c.append(&widgets::progress(p as f64 / 100.0, "accent"));
                }
                _ => {
                    let pb = widgets::progress(0.0, "accent");
                    let p2 = pb.clone();
                    glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
                        if p2.root().is_none() {
                            return glib::ControlFlow::Break;
                        }
                        p2.pulse();
                        glib::ControlFlow::Continue
                    });
                    c.append(&pb);
                }
            }
            let card = widgets::card(&c, None);
            card.set_margin_start(0);
            card.set_margin_end(0);
            b.append(&card);
            b.append(&widgets::text(t("Don't unplug the device. Leaving this page doesn't stop the update."), &["dim-label", "caption"]));
        }
        Fw::Done(v, changed) => {
            let v = v.unwrap_or_default();
            b.append(&ok_card(&if changed { f("Updated. The device now runs version {a0}.", &[("a0", &v)]) } else { f("The device restarted and reports version {a0}. If that's still the old version, check again in a few minutes.", &[("a0", &v)]) }));
        }
        Fw::Failed(msg) => {
            let w = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            w.add_css_class("banner");
            w.add_css_class("error");
            w.set_margin_start(0);
            w.set_margin_end(0);
            w.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
            let l = widgets::text(&msg, &[]);
            l.set_hexpand(true);
            w.append(&l);
            b.append(&w);
            b.append(&check_btn(t("Check again")));
        }
    }
    s.holder.append(&b);
}

pub fn open(win: &Window, id: &str) {
    let holder = widgets::column();
    let (page, _) = widgets::page(t("Firmware update"), &widgets::scroll(&holder));
    let s = Rc::new(Screen { win: win.clone(), id: id.to_string(), state: RefCell::new(Fw::Idle), holder, inhibit: RefCell::new(None) });
    render(&s);
    let s2 = s.clone();
    page.connect_hidden(move |_| uninhibit(&s2));
    win.push(&page);
}
