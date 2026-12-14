// SPDX-License-Identifier: GPL-3.0-only
//! Device info (DeviceInfoScreen.kt): everything get_device_info tells about the hardware and connection.

use adw::prelude::*;

use crate::data::devices;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::util::error_message;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

fn content(id: &str) -> gtk::Box {
    let body = widgets::column();
    let Some(d) = devices::device(id) else { return body };
    let st = devices::state(id);
    let info = st.as_ref().and_then(|s| s.info.clone());
    let unknown = t("Unknown");
    let or = |v: Option<String>| v.filter(|x| !x.trim().is_empty()).unwrap_or_else(|| unknown.to_string());
    let g = Group::new(Some(t("Device")));
    g.add(&widgets::row(t("Name"), Some(&d.label(st.as_ref())), None));
    g.add(&widgets::row(t("Model"), Some(&or(info.as_ref().map(|i| i.model.clone()).or(Some(d.model.clone())))), None));
    g.add(&widgets::row(t("Type"), Some(&or(info.as_ref().map(|i| i.kind_type.clone()).or(Some(d.kind_type.clone())))), None));
    g.add(&widgets::row(t("Firmware version"), Some(&or(info.as_ref().and_then(|i| i.fw_version.clone()))), None));
    g.add(&widgets::row(t("Hardware version"), Some(&or(info.as_ref().and_then(|i| i.hw_version.clone()))), None));
    if info.as_ref().is_some_and(|i| i.overheated) {
        g.add(&widgets::row(t("Overheated"), Some(t("The device reports that it's too hot")), Some("dialog-warning-symbolic")));
    }
    body.append(&g.root);
    let g = Group::new(Some(t("Network")));
    g.add(&widgets::row(t("IP address"), Some(&d.ip), None));
    g.add(&widgets::row(t("MAC address"), Some(&or(info.as_ref().and_then(|i| i.mac.clone()).or(Some(d.mac.clone())))), None));
    g.add(&widgets::row(t("Wi-Fi network"), Some(&or(info.as_ref().and_then(|i| i.ssid.clone()))), None));
    let signal = match (info.as_ref().and_then(|i| i.rssi), info.as_ref().and_then(|i| i.signal_level)) {
        (Some(r), Some(l)) => f("{a0} dBm (level {a1} of 3)", &[("a0", &r), ("a1", &l)]),
        (Some(r), None) => format!("{r} dBm"),
        _ => unknown.to_string(),
    };
    g.add(&widgets::row(t("Signal"), Some(&signal), None));
    let proto = match st.as_ref().and_then(|s| s.error.clone()) {
        Some(e) => error_message(&e),
        None if st.as_ref().is_some_and(|s| s.legacy_protocol) => t("securePassthrough (older firmware), encrypted, on your local network").into(),
        None => t("KLAP, encrypted, on your local network").into(),
    };
    g.add(&widgets::row(t("Connection"), Some(&proto), None));
    body.append(&g.root);
    body
}

pub fn open(win: &Window, id: &str) {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    holder.append(&content(id));
    let (page, _) = widgets::page(t("Device info"), &widgets::scroll(&holder));
    let (h2, idc) = (holder.clone(), id.to_string());
    devices::watch(&holder, move || {
        widgets::clear_box(&h2);
        h2.append(&content(&idc));
    });
    let idc = id.to_string();
    rt::spawn_local(async move { devices::refresh(&idc).await });
    win.push(&page);
}
