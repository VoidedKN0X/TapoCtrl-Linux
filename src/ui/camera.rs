// SPDX-License-Identifier: GPL-3.0-only
//! One camera (CameraScreen.kt): privacy mode, pan and tilt with the camera's saved positions (on cameras
//! that have them), its details and restart. Opening and refreshing only read; each command is sent from
//! a tap and never sent twice. The live picture ([crate::ui::live]) sits above them and plays only while
//! this page is on screen.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::data::devices;
use crate::i18n::t;
use crate::rt;
use crate::tapo::camera::{PAN_STEP, TILT_STEP};
use crate::ui::device::{error_banner, hero_card, remove_row};
use crate::ui::util;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

fn arrow(win: &Window, id: &str, icon: &str, tip: &str, x: i64, y: i64) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["square-button", "jog-button"]).build();
    let (w, idc) = (win.clone(), id.to_string());
    b.connect_clicked(move |_| {
        let (w, idc) = (w.clone(), idc.clone());
        rt::spawn_local(async move { util::toast_err(&w, devices::move_camera(&idc, x, y).await) });
    });
    b
}

fn content(win: &Window, id: &str, page: &adw::NavigationPage) -> gtk::Box {
    let body = widgets::column();
    let Some(d) = devices::device(id) else { return body };
    let st = devices::state(id).unwrap_or_default();
    page.set_title(&d.label(Some(&st)));
    if let Some(e) = &st.error {
        error_banner(win, e, &body);
    }
    let cam = st.camera.clone();
    let privacy = cam.as_ref().and_then(|c| c.privacy);
    let big = match privacy {
        Some(true) => t("privacy|On"),
        Some(false) => t("privacy|Off"),
        None => "–",
    };
    let sub = match privacy {
        Some(true) => t("The lens is covered: no video. Tap to turn privacy mode off"),
        Some(false) => t("The camera is watching. Tap to turn privacy mode on"),
        None if st.busy => t("Connecting…"),
        None => t("State unknown"),
    };
    let action: Option<Box<dyn Fn()>> = match (privacy, &st.error) {
        (Some(p), None) => {
            let (w, idc) = (win.clone(), id.to_string());
            Some(Box::new(move || {
                let (w, idc) = (w.clone(), idc.clone());
                rt::spawn_local(async move { util::toast_err(&w, devices::set_privacy(&idc, !p).await) });
            }))
        }
        _ => None,
    };
    let meta = cam.as_ref().map(|c| c.model.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| if d.model.is_empty() { d.ip.clone() } else { d.model.clone() });
    body.append(&hero_card(t("Privacy mode"), &meta, big, sub, action));
    if let Some(c) = cam.as_ref().filter(|c| c.can_pan_tilt()) {
        let g = Group::new(Some(t("Pan and tilt"))).with_footer(t("Each tap turns the camera one step. Needs confirming on your device: the open-source Tapo projects disagree on which way is left and right, so the left and right arrows may be swapped on your camera."));
        let pad = gtk::Grid::builder().row_spacing(8).column_spacing(8).halign(gtk::Align::Center).margin_top(16).margin_bottom(16).build();
        pad.attach(&arrow(win, id, "go-up-symbolic", t("Tilt up"), 0, TILT_STEP), 1, 0, 1, 1);
        pad.attach(&arrow(win, id, "go-previous-symbolic", t("Turn left"), -PAN_STEP, 0), 0, 1, 1, 1);
        pad.attach(&arrow(win, id, "go-next-symbolic", t("Turn right"), PAN_STEP, 0), 2, 1, 1, 1);
        pad.attach(&arrow(win, id, "go-down-symbolic", t("Tilt down"), 0, -TILT_STEP), 1, 2, 1, 1);
        g.add(&gtk::ListBoxRow::builder().activatable(false).child(&pad).build());
        body.append(&g.root);
        let g = Group::new(Some(t("Saved positions")));
        if c.presets.is_empty() {
            g.set_footer(Some(t("No positions are saved on this camera. You can save them in the Tapo app.")));
            g.list.set_visible(false);
        }
        for p in &c.presets {
            let (w, idc, pid) = (win.clone(), id.to_string(), p.id.clone());
            g.add(&widgets::button_row(&p.name, None, Some("mark-location-symbolic"), move || {
                let (w, idc, pid) = (w.clone(), idc.clone(), pid.clone());
                rt::spawn_local(async move { util::toast_err(&w, devices::goto_camera_preset(&idc, &pid).await) });
            }));
        }
        body.append(&g.root);
    }
    let g = Group::new(Some(t("Device")));
    let dash = |v: Option<String>| v.filter(|x| !x.trim().is_empty()).unwrap_or_else(|| "–".into());
    g.add(&widgets::value_row(t("Model"), &dash(cam.as_ref().map(|c| c.model.clone()).filter(|m| !m.is_empty()).or(Some(d.model.clone())))));
    g.add(&widgets::value_row(t("Firmware version"), &dash(cam.as_ref().and_then(|c| c.fw_version.clone()).map(|v| v.split(' ').next().unwrap_or("").to_string()))));
    g.add(&widgets::value_row(t("Hardware version"), &dash(cam.as_ref().and_then(|c| c.hw_version.clone()))));
    g.add(&widgets::value_row(t("MAC address"), &dash(cam.as_ref().and_then(|c| c.mac.clone()).or(Some(d.mac.clone())))));
    g.add(&widgets::value_row(t("IP address"), &d.ip));
    let cert = widgets::row(t("Certificate (SHA-256)"), Some(if d.cert_sha256.is_empty() { t("Not confirmed on this phone") } else { &d.cert_sha256 }), None);
    cert.add_css_class("mono-subtitle");
    g.add(&cert);
    let (w, idc) = (win.clone(), id.to_string());
    let restart = widgets::button_row(t("Restart camera"), Some(t("It's offline for a minute or two")), Some("system-reboot-symbolic"), move || {
        let (w2, idc) = (w.clone(), idc.clone());
        widgets::confirm(&w, t("Restart the camera?"), Some(t("The camera restarts and doesn't record or stream until it's back, usually within a minute or two.")), t("Restart camera"), false, move || {
            let (w, idc) = (w2.clone(), idc.clone());
            rt::spawn_local(async move {
                match devices::reboot_camera(&idc).await {
                    Some(e) => w.toast(&util::error_message(&e)),
                    None => w.toast(t("The camera is restarting")),
                }
            });
        });
    });
    restart.set_sensitive(st.error.is_none() && cam.is_some());
    g.add(&restart);
    g.add(&remove_row(win, id));
    body.append(&g.root);
    body
}

pub fn open(win: &Window, id: &str) {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let live = devices::device(id).map(|d| crate::ui::live::Live::new(win, &d.ip));
    if let Some(l) = &live {
        outer.append(&l.root);
    }
    outer.append(&holder);
    let sc = widgets::scroll(&outer);
    let (page, header) = widgets::page("", &sc);
    let fill: Rc<dyn Fn()> = {
        let (win, holder, page, sc, idc) = (win.clone(), holder.clone(), page.clone(), sc.clone(), id.to_string());
        Rc::new(move || {
            if devices::device(&idc).is_none() {
                return;
            }
            if let Some(l) = &live {
                let st = devices::state(&idc).unwrap_or_default();
                let privacy = st.camera.as_ref().and_then(|c| c.privacy);
                // Nothing to show for a camera that doesn't answer at all.
                l.root.set_visible(!(st.error.is_some() && privacy.is_none()));
                l.set_privacy(if st.error.is_some() { None } else { privacy });
            }
            let pos = sc.vadjustment().value();
            widgets::clear_box(&holder);
            holder.append(&content(&win, &idc, &page));
            let adj = sc.vadjustment();
            glib::idle_add_local_once(move || adj.set_value(pos));
        })
    };
    fill();
    {
        let idc = id.to_string();
        let last = std::cell::RefCell::new(devices::state(&idc));
        let f2 = fill.clone();
        devices::watch(&holder, move || {
            let now = devices::state(&idc);
            if *last.borrow() != now {
                last.replace(now);
                f2();
            }
        });
    }
    let idc = id.to_string();
    header.pack_end(&widgets::icon_button("view-refresh-symbolic", t("Refresh"), move |b| {
        let (idc, b) = (idc.clone(), b.clone());
        b.set_sensitive(false);
        rt::spawn_local(async move {
            devices::ask_again();
            devices::refresh(&idc).await;
            b.set_sensitive(true);
        });
    }));
    let idc = id.to_string();
    rt::spawn_local(async move { devices::refresh(&idc).await });
    win.push(&page);
}
