// SPDX-License-Identifier: GPL-3.0-only
//! One device (DeviceScreen.kt): power, brightness and colour for lights, effects and presets, a strip's
//! sockets or a hub's sensors, energy for plugs that measure it, the settings on the device, time on,
//! and rename, device info, firmware and remove. Opening and refreshing only read; every change is sent
//! from a tap on its control.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serde_json::json;

use crate::data::devices::{self, DeviceState};
use crate::data::prefs;
use crate::i18n::{f, t};
use crate::rt;
use crate::tapo::TapoError;
use crate::tapo::model::{self, ChildInfo, ChildKind, PowerCut, components};
use crate::ui::util::{self, error_message, hm, num};
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

thread_local! {
    /// When a slider was last moved: the page isn't rebuilt under your finger.
    static TOUCHED: Cell<i64> = const { Cell::new(0) };
    /// The sliders on the page: true while a finger is on one.
    static HELD: RefCell<Vec<std::rc::Weak<Cell<bool>>>> = const { RefCell::new(vec![]) };
}

fn now_ms() -> i64 {
    glib::monotonic_time() / 1000
}

fn touched_recently() -> bool {
    let held = HELD.with_borrow_mut(|l| {
        l.retain(|h| h.strong_count() > 0);
        l.iter().any(|h| h.upgrade().is_some_and(|h| h.get()))
    });
    held || now_ms() - TOUCHED.with(|t| t.get()) < 1500
}

/// A labelled slider that sends its value once you stop moving it.
pub fn slider(title: &str, value: i64, min: i64, max: i64, step: i64, display: Rc<dyn Fn(i64) -> String>, commit: impl Fn(i64) + 'static) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    b.add_css_class("slider-row");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top.append(&gtk::Label::builder().label(title).xalign(0.0).hexpand(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build());
    let val = gtk::Label::builder().label(display(value)).css_classes(["meta"]).build();
    top.append(&val);
    b.append(&top);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min as f64, max as f64, step as f64);
    scale.set_value(value.clamp(min, max) as f64);
    scale.add_css_class("ctrl-scale");
    b.append(&scale);
    let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));
    let commit = Rc::new(commit);
    let last = Rc::new(Cell::new(value));
    let whole = move |v: f64| ((v / step as f64).round() as i64 * step).clamp(min, max);
    scale.connect_value_changed(move |s| {
        val.set_label(&display(whole(s.value())));
        TOUCHED.with(|t| t.set(now_ms()));
    });
    let held = crate::ui::slider::sends(&scale, move |v| {
        let v = whole(v);
        if let Some(id) = pending.take() {
            id.remove();
        }
        let (commit, last, p2) = (commit.clone(), last.clone(), pending.clone());
        pending.set(Some(glib::timeout_add_local_once(std::time::Duration::from_millis(450), move || {
            p2.set(None);
            if last.get() != v {
                last.set(v);
                commit(v);
            }
        })));
    });
    HELD.with_borrow_mut(|l| l.push(Rc::downgrade(&held)));
    let row = gtk::ListBoxRow::builder().activatable(false).child(&b).build();
    row.upcast()
}

fn stat_tile(label: &str, value: &str, sub: Option<&str>) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("stat-card");
    b.set_hexpand(true);
    b.append(&gtk::Label::builder().label(label.to_uppercase()).xalign(0.0).wrap(true).css_classes(["stat-label"]).build());
    b.append(&gtk::Label::builder().label(value).xalign(0.0).css_classes(["stat-value"]).build());
    if let Some(s) = sub {
        b.append(&gtk::Label::builder().label(s).xalign(0.0).css_classes(["meta"]).build());
    }
    b.upcast()
}

pub fn stat_row(a: gtk::Widget, b: gtk::Widget) -> gtk::Box {
    let r = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(12).homogeneous(true).build();
    r.append(&a);
    r.append(&b);
    // (Large text: the two tiles stand below each other then.)
    crate::ui::fit::row(&r);
    r
}

/// The error on a device page, selectable so it can be copied into a report, with a way to the account.
pub fn error_banner(win: &Window, e: &TapoError, body: &gtk::Box) {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.add_css_class("banner");
    b.add_css_class("error");
    b.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
    let l = widgets::text(&error_message(e), &[]);
    l.set_selectable(true);
    l.set_hexpand(true);
    b.append(&l);
    body.append(&b);
    if e.is_account() {
        let g = Group::new(None);
        let w = win.clone();
        g.add(&widgets::nav_row(t("Tapo account"), Some(t("Enter or check your account")), Some("dialog-password-symbolic"), move || crate::ui::account::open(&w)));
        body.append(&g.root);
    }
}

/// The big accent card: its label, a big word, a line under it; tappable when `on` is given.
pub fn hero_card(label: &str, meta: &str, big: &str, sub: &str, on: Option<Box<dyn Fn()>>) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("hero");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["hero-label"]).build());
    head.append(&gtk::Label::builder().label(meta).css_classes(["hero-label"]).build());
    b.append(&head);
    b.set_spacing(14);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.append(&gtk::Label::builder().label(big).xalign(0.0).css_classes(if widgets::large_text() { vec!["hero-number", "small"] } else { vec!["hero-number"] }).build());
    text.append(&gtk::Label::builder().label(sub).xalign(0.0).wrap(true).build());
    b.append(&text);
    let btn = gtk::Button::builder().child(&b).css_classes(["card-button", "hero-button"]).margin_start(20).margin_end(20).margin_top(10).margin_bottom(10).sensitive(on.is_some()).build();
    if let Some(f) = on {
        btn.connect_clicked(move |_| f());
    }
    btn.upcast()
}

fn send(win: &Window, id: &str, params: serde_json::Value) {
    let (w, id) = (win.clone(), id.to_string());
    rt::spawn_local(async move { util::toast_err(&w, devices::set(&id, params).await) });
}

fn light_controls(win: &Window, id: &str, info: &model::DeviceInfo, body: &gtk::Box) {
    if !info.has_brightness() && !info.has_color_temp() && !info.has_color() {
        return;
    }
    let g = Group::new(Some(t("Light")));
    if let Some(br) = info.brightness {
        let (w, id) = (win.clone(), id.to_string());
        g.add(&slider(t("Brightness"), br, 1, 100, 1, Rc::new(|v| format!("{v} %")), move |v| send(&w, &id, json!({"brightness": v}))));
    }
    if info.has_color_temp() {
        let (lo, hi) = info.color_temp_range;
        let temp = info.color_temp.unwrap_or(0);
        // Colour bulbs report color_temp 0 while showing a colour.
        let in_colour = temp == 0;
        let (w, id) = (win.clone(), id.to_string());
        let moved = Rc::new(Cell::new(false));
        let m2 = moved.clone();
        g.add(&slider(t("Colour temperature"), if in_colour { (lo + hi) / 2 } else { temp }, lo, hi, 100, Rc::new(move |v| if in_colour && !m2.get() { t("Colour").to_string() } else { format!("{v} K") }), move |v| {
            moved.set(true);
            send(&w, &id, json!({"color_temp": v}))
        }));
    }
    if let (Some(hue), Some(sat)) = (info.hue, info.saturation) {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("slider-row");
        row.append(&gtk::Label::builder().label(t("Colour")).xalign(0.0).hexpand(true).build());
        let sw = gtk::DrawingArea::builder().content_width(44).content_height(24).build();
        let hs = Rc::new(Cell::new((hue, sat)));
        let h2 = hs.clone();
        sw.set_draw_func(move |_, cr, w, h| {
            let (hu, sa) = h2.get();
            let c = gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0);
            let _ = c;
            let (r, g, b) = hsv(hu.clamp(0, 359) as f64, (sa as f64 / 100.0).clamp(0.0, 1.0), 1.0);
            rounded(cr, 0.5, 0.5, w as f64 - 1.0, h as f64 - 1.0, 8.0);
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(0.5, 0.5, 0.5, 0.6);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        });
        row.append(&sw);
        g.add(&gtk::ListBoxRow::builder().activatable(false).child(&row).build());
        let (w, idc, hs1, sw1) = (win.clone(), id.to_string(), hs.clone(), sw.clone());
        g.add(&slider(t("Hue"), hue, 0, 360, 1, Rc::new(|v| format!("{v}°")), move |v| {
            let (_, s) = hs1.get();
            hs1.set((v, s));
            sw1.queue_draw();
            send(&w, &idc, json!({"hue": v, "saturation": s, "color_temp": 0}));
        }));
        let (w, idc) = (win.clone(), id.to_string());
        g.add(&slider(t("Saturation"), sat, 1, 100, 1, Rc::new(|v| format!("{v} %")), move |v| {
            let (h, _) = hs.get();
            hs.set((h, v));
            sw.queue_draw();
            send(&w, &idc, json!({"hue": h, "saturation": v, "color_temp": 0}));
        }));
    }
    body.append(&g.root);
}

pub fn hsv(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

pub fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
    cr.close_path();
}

/// Presets saved on the device, and effects (a strip's built-in ones or a colour bulb's Party and Relax).
fn effects_group(win: &Window, id: &str, s: &DeviceState, body: &gtk::Box) {
    let Some(info) = &s.info else { return };
    let presets = s.presets.clone().unwrap_or_default();
    let strip: Vec<String> = if s.has(components::STRIP_EFFECT) { model::strip_effects().iter().map(model::effect_name).collect() } else { vec![] };
    let bulb = s.bulb_effects.clone().unwrap_or_default();
    if presets.is_empty() && strip.is_empty() && bulb.is_empty() {
        return;
    }
    let g = Group::new(Some(t("Effects and presets"))).with_footer(t("Presets are the light settings saved on the device in the Tapo app. Effects are the device's own built-in effects; a strip's effects are sent the way the open-source python-kasa project defines them. Each is sent only when you tap it."));
    let current = info.effect.as_ref().filter(|e| e.enabled);
    if !strip.is_empty() {
        let mut opts = vec![(None, t("effect|Off").to_string())];
        opts.extend(strip.iter().map(|n| (Some(n.clone()), n.clone())));
        let (w, idc) = (win.clone(), id.to_string());
        g.add(&widgets::choice_row(win, t("Effect"), Some("starred-symbolic"), opts, current.and_then(|e| e.name.clone()), move |v: Option<String>| {
            let (w, idc) = (w.clone(), idc.clone());
            rt::spawn_local(async move { util::toast_err(&w, devices::set_strip_effect(&idc, v.as_deref()).await) });
        }));
    }
    if !bulb.is_empty() {
        let mut opts = vec![(None, t("effect|Off").to_string())];
        opts.extend(bulb.iter().map(|e| {
            let label = if !e.default_name {
                e.name.clone()
            } else if e.id == "L1" {
                t("Party").to_string()
            } else if e.id == "L2" {
                t("Relax").to_string()
            } else {
                e.name.clone()
            };
            (Some(e.id.clone()), label)
        }));
        let (w, idc) = (win.clone(), id.to_string());
        g.add(&widgets::choice_row(win, t("Effect"), Some("starred-symbolic"), opts, current.and_then(|e| e.id.clone()), move |v: Option<String>| {
            let (w, idc) = (w.clone(), idc.clone());
            rt::spawn_local(async move { util::toast_err(&w, devices::set_bulb_effect(&idc, v.as_deref()).await) });
        }));
    }
    for (i, p) in presets.iter().enumerate() {
        let mut parts = vec![format!("{} %", p.brightness)];
        if let Some(ct) = p.color_temp {
            parts.push(format!("{ct} K"));
        }
        if let (Some(h), Some(sa), None) = (p.hue, p.saturation, p.color_temp) {
            parts.push(format!("{h}° · {sa} %"));
        }
        let (w, idc, p2) = (win.clone(), id.to_string(), p.clone());
        g.add(&widgets::button_row(&f("Preset {a0}", &[("a0", &(i + 1))]), Some(&parts.join(" · ")), Some("color-select-symbolic"), move || {
            let (w, idc, p3) = (w.clone(), idc.clone(), p2.clone());
            rt::spawn_local(async move { util::toast_err(&w, devices::apply_preset(&idc, &p3).await) });
        }));
    }
    body.append(&g.root);
}

fn child_status(c: &ChildInfo) -> String {
    let mut v = vec![];
    if c.online == Some(false) {
        v.push(t("Offline"));
    }
    if c.low_battery == Some(true) {
        v.push(t("Battery low"));
    }
    v.join(" · ")
}

fn sensor_value(c: &ChildInfo) -> Option<String> {
    match c.kind() {
        ChildKind::Temperature => {
            let mut v = vec![];
            if let Some(tmp) = c.temperature {
                v.push(format!("{} {}", num(tmp, 1), if c.fahrenheit { "°F" } else { "°C" }));
            }
            if let Some(h) = c.humidity {
                v.push(format!("{h} %"));
            }
            (!v.is_empty()).then(|| v.join(" · "))
        }
        ChildKind::Contact => Some(if c.open == Some(true) { t("Open").into() } else { t("Closed").into() }),
        ChildKind::Motion => Some(if c.detected == Some(true) { t("Motion").into() } else { t("No motion").into() }),
        _ => None,
    }
}

fn child_icon(k: ChildKind) -> &'static str {
    match k {
        ChildKind::Temperature => "tapo-thermo-symbolic",
        ChildKind::Contact => "tapo-door-symbolic",
        ChildKind::Motion => "tapo-motion-symbolic",
        ChildKind::Button => "media-record-symbolic",
        ChildKind::Switch => "tapo-toggle-symbolic",
        ChildKind::Socket => "tapo-plug-symbolic",
        ChildKind::Other => "applications-system-symbolic",
    }
}

/// A power strip's sockets (each with its own switch) or a hub's sensors and switches (sensors read-only).
fn children_group(win: &Window, id: &str, hub: bool, kids: &[ChildInfo], body: &gtk::Box) {
    let mut sorted = kids.to_vec();
    sorted.sort_by(|a, b| a.position.unwrap_or(i64::MAX).cmp(&b.position.unwrap_or(i64::MAX)).then(a.nickname.cmp(&b.nickname)));
    let g = Group::new(Some(if hub { t("Sensors and switches") } else { t("Sockets") })).with_footer(if hub {
        t("What the hub reports about the sensors and switches paired with it. Sensors are shown only: TapoCtrl doesn't change their settings. Pull down on Home or tap Refresh for the latest readings.")
    } else {
        t("Each socket switches on its own. A tap sends the change for that socket only.")
    });
    for (i, c) in sorted.iter().enumerate() {
        let name = if c.nickname.trim().is_empty() { f("Socket {a0}", &[("a0", &c.position.unwrap_or(i as i64 + 1))]) } else { c.nickname.clone() };
        let st = child_status(c);
        if c.switchable() {
            let (w, idc, cid) = (win.clone(), id.to_string(), c.device_id.clone());
            g.add(&widgets::switch_row(&name, Some(&st), Some(if c.kind() == ChildKind::Switch { "tapo-toggle-symbolic" } else { "tapo-plug-symbolic" }), c.on == Some(true), move |v| {
                let (w, idc, cid) = (w.clone(), idc.clone(), cid.clone());
                rt::spawn_local(async move { util::toast_err(&w, devices::set_child_on(&idc, &cid, v).await) });
            }));
        } else {
            let sub: Vec<String> = [c.model.clone(), st].into_iter().filter(|x| !x.is_empty()).collect();
            // In large text the value goes under the name.
            let (value, under) = if widgets::large_text() { (None, sensor_value(c)) } else { (sensor_value(c), None) };
            let sub: Vec<String> = under.into_iter().chain(sub).collect();
            let r = widgets::row(&name, Some(&sub.join(" · ")), Some(child_icon(c.kind())));
            if let Some(v) = value {
                r.add_suffix(&gtk::Label::builder().label(v).css_classes(["dim-label", "numeric"]).build());
            }
            if c.kind() == ChildKind::Temperature {
                // Its last 24 hours.
                r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                r.set_activatable(true);
                let (w, idc, cid) = (win.clone(), id.to_string(), c.device_id.clone());
                r.connect_activated(move |_| crate::ui::climate::open(&w, &idc, &cid));
            }
            g.add(&r);
        }
    }
    body.append(&g.root);
}

fn energy_group(win: &Window, id: &str, s: &DeviceState, body: &gtk::Box) {
    let Some(e) = &s.energy else { return };
    let p = prefs::load();
    let price = p.tariff_per_kwh();
    let kwh = |wh: Option<f64>| wh.map(|w| format!("{} kWh", num(w / 1000.0, 2))).unwrap_or_else(|| "–".into());
    let cost = |wh: Option<f64>| -> Option<String> { Some(format!("{} {}", num(wh? / 1000.0 * price?, 2), p.currency)) };
    let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
    b.set_margin_start(20);
    b.set_margin_end(20);
    b.set_margin_top(10);
    let l = widgets::label(t("Energy"));
    l.set_margin_start(10);
    b.append(&l);
    b.append(&stat_row(stat_tile(t("Power now"), &e.power_w.map(|w| format!("{} W", num(w, 1))).unwrap_or_else(|| "–".into()), None), stat_tile(t("Today"), &kwh(e.today_wh), cost(e.today_wh).as_deref())));
    b.append(&stat_row(stat_tile(t("This month"), &kwh(e.month_wh), cost(e.month_wh).as_deref()), stat_tile(t("On today"), &hm(e.today_minutes), None)));
    let foot = widgets::text(if price.is_none() { t("Measured by the plug. Set your electricity price in Settings to see an estimated cost.") } else { t("Measured by the plug. Costs are an estimate from your tariff in Settings.") }, &["group-footer"]);
    body.append(&b);
    body.append(&foot);
    let g = Group::new(None);
    let (w, idc) = (win.clone(), id.to_string());
    g.add(&widgets::nav_row(t("Energy use"), Some(t("Today, 7 days, 30 days and 12 months, from the plug's own memory")), Some("tapo-chart-symbolic"), move || crate::ui::energy::open(&w, &idc)));
    body.append(&g.root);
}

/// The status light and auto-off (when the device has them), after a power cut (shown only), time on.
fn settings_group(win: &Window, id: &str, s: &DeviceState, body: &gtk::Box) {
    let power_cut = s.info.as_ref().and_then(|i| i.power_cut);
    let led_on = s.led.as_ref().and_then(|l| l.on());
    if led_on.is_some() || s.auto_off.is_some() || power_cut.is_some() {
        let g = Group::new(Some(t("Settings on the device")));
        if power_cut.is_some() {
            g.set_footer(Some(t("After a power cut is shown as the device reports it. Changing it isn't offered yet: the exact command for it couldn't be confirmed from established open-source Tapo projects, and TapoCtrl never sends guessed commands. Use the Tapo app to change it.")));
        }
        if let Some(on) = led_on {
            let (w, idc) = (win.clone(), id.to_string());
            g.add(&widgets::switch_row(t("Status light"), Some(t("The small light on the device")), Some("emoji-objects-symbolic"), on, move |v| {
                let (w, idc) = (w.clone(), idc.clone());
                rt::spawn_local(async move { util::toast_err(&w, devices::set_led(&idc, v).await) });
            }));
        }
        if let Some(a) = &s.auto_off {
            let (w, idc, delay) = (win.clone(), id.to_string(), a.delay_min);
            g.add(&widgets::switch_row(t("Auto-off"), Some(&f("Switches off by itself {a0} minutes after it was switched on", &[("a0", &a.delay_min)])), Some("alarm-symbolic"), a.enabled, move |v| {
                let (w, idc) = (w.clone(), idc.clone());
                rt::spawn_local(async move { util::toast_err(&w, devices::set_auto_off(&idc, v, delay).await) });
            }));
            let mut choices = vec![5, 10, 15, 30, 60, 120, 240, 480, a.delay_min];
            choices.sort();
            choices.dedup();
            let (w, idc, enabled) = (win.clone(), id.to_string(), a.enabled);
            g.add(&widgets::choice_row(win, t("Auto-off after"), Some("alarm-symbolic"), choices.iter().map(|m| (*m, f("{a0} min", &[("a0", m)]))).collect(), a.delay_min, move |m| {
                let (w, idc) = (w.clone(), idc.clone());
                rt::spawn_local(async move { util::toast_err(&w, devices::set_auto_off(&idc, enabled, m).await) });
            }));
        }
        if let Some(pc) = power_cut {
            let r = widgets::row(t("After a power cut"), Some(t("Needs confirming on your device")), Some("system-shutdown-symbolic"));
            r.add_suffix(&gtk::Label::builder().label(match pc {
                PowerCut::LastState => t("Last state"),
                PowerCut::AlwaysOn => t("On"),
                PowerCut::AlwaysOff => t("Off"),
            }).wrap(true).natural_wrap_mode(gtk::NaturalWrapMode::None).justify(gtk::Justification::Right).xalign(1.0).css_classes(["dim-label"]).build());
            g.add(&r);
        }
        body.append(&g.root);
    }
    if let Some(u) = &s.usage {
        if u.today.is_some() || u.past7.is_some() || u.past30.is_some() {
            let g = Group::new(Some(t("Time on"))).with_footer(t("How long the device was switched on, as the device counts it."));
            g.add(&widgets::value_row(t("Today"), &hm(u.today)));
            g.add(&widgets::value_row(t("Last 7 days"), &hm(u.past7)));
            g.add(&widgets::value_row(t("Last 30 days"), &hm(u.past30)));
            body.append(&g.root);
        }
    }
}

fn content(win: &Window, id: &str, page: &adw::NavigationPage) -> gtk::Box {
    let body = widgets::column();
    let Some(d) = devices::device(id) else { return body };
    let st = devices::state(id).unwrap_or_default();
    page.set_title(&d.label(Some(&st)));
    if let Some(e) = &st.error {
        error_banner(win, e, &body);
    }
    let info = st.info.clone();
    let on = info.as_ref().and_then(|i| i.on);
    // A hub has no power of its own to switch: its sensors and switches are listed below. The same for a strip that only
    // answers for its sockets: "State unknown" stood above the sockets' switches.
    let only_parts = on.is_none() && st.error.is_none() && st.children.as_ref().is_some_and(|k| !k.is_empty());
    if !only_parts && !info.as_ref().is_some_and(|i| i.is_hub()) {
        let label = info.as_ref().map(|i| i.model.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| if d.model.is_empty() { d.ip.clone() } else { d.model.clone() });
        let big = match on {
            Some(true) => t("On"),
            Some(false) => t("Off"),
            None => "–",
        };
        let sub = match on {
            Some(true) => t("Tap to turn off"),
            Some(false) => t("Tap to turn on"),
            None if st.busy => t("Connecting…"),
            None => t("State unknown"),
        };
        let action: Option<Box<dyn Fn()>> = match (on, &st.error) {
            (Some(o), None) => {
                let (w, idc) = (win.clone(), id.to_string());
                Some(Box::new(move || {
                    let (w, idc) = (w.clone(), idc.clone());
                    rt::spawn_local(async move { util::toast_err(&w, devices::set_on(&idc, !o).await) });
                }))
            }
            _ => None,
        };
        // (Model not known yet: the address stands there once, not twice.)
        body.append(&hero_card(&label, if label == d.ip { "" } else { &d.ip }, big, sub, action));
    }
    if let Some(i) = &info {
        if i.is_light() || i.is_switch() {
            light_controls(win, id, i, &body);
        }
        if i.is_light() {
            effects_group(win, id, &st, &body);
        }
    }
    if let Some(kids) = st.children.as_ref().filter(|k| !k.is_empty()) {
        children_group(win, id, info.as_ref().is_some_and(|i| i.is_hub()), kids, &body);
    }
    if info.as_ref().is_some_and(|i| i.is_plug()) && st.energy_supported == Some(true) {
        energy_group(win, id, &st, &body);
    }
    settings_group(win, id, &st, &body);
    let g = Group::new(Some(t("Device")));
    let current_name = info.as_ref().map(|i| i.nickname.clone()).unwrap_or_else(|| d.name.clone());
    let (w, idc, cn) = (win.clone(), id.to_string(), current_name.clone());
    let rename = widgets::nav_row(t("Rename"), Some(&current_name), Some("document-edit-symbolic"), move || {
        let (w2, idc) = (w.clone(), idc.clone());
        widgets::ask_text(&w, t("Rename"), None, t("Name"), &cn, t("Save"), widgets::some_text, move |name| {
            let (w, idc) = (w2.clone(), idc.clone());
            let name: String = name.chars().take(32).collect();
            rt::spawn_local(async move { util::toast_err(&w, devices::rename(&idc, &name).await) });
        });
    });
    rename.set_sensitive(info.is_some());
    g.add(&rename);
    let (w, idc) = (win.clone(), id.to_string());
    g.add(&widgets::nav_row(t("Device info"), Some(t("Model, firmware, MAC address and signal")), Some("help-about-symbolic"), move || crate::ui::info::open(&w, &idc)));
    let (w, idc) = (win.clone(), id.to_string());
    let fw_sub = info.as_ref().and_then(|i| i.fw_version.clone()).map(|v| f("Version {a0}", &[("a0", &v)]));
    g.add(&widgets::nav_row(t("Firmware update"), fw_sub.as_deref(), Some("software-update-available-symbolic"), move || crate::ui::firmware::open(&w, &idc)));
    g.add(&remove_row(win, id));
    body.append(&g.root);
    body
}

/// "Remove from TapoCtrl", in red, with a confirmation.
pub fn remove_row(win: &Window, id: &str) -> adw::ActionRow {
    let (w, idc) = (win.clone(), id.to_string());
    let r = widgets::button_row(t("Remove from TapoCtrl"), Some(t("The device itself isn't reset")), Some("user-trash-symbolic"), move || {
        let (w2, idc) = (w.clone(), idc.clone());
        widgets::confirm(&w, t("Remove this device?"), Some(t("TapoCtrl stops showing it. The device keeps its settings and stays on your Wi-Fi; you can add it again any time.")), t("Remove from TapoCtrl"), true, move || {
            if !devices::remove(&idc) {
                w2.toast(devices::not_removed());
                return;
            }
            w2.nav().pop_to_tag("home");
        });
    });
    r.add_css_class("destructive-row");
    r
}

pub fn open(win: &Window, id: &str) {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let sc = widgets::scroll(&holder);
    let (page, header) = widgets::page("", &sc);
    let idc = id.to_string();
    let fill: Rc<dyn Fn()> = {
        let (win, holder, page, sc, idc) = (win.clone(), holder.clone(), page.clone(), sc.clone(), idc.clone());
        Rc::new(move || {
            if devices::device(&idc).is_none() {
                // Removed: nothing to show.
                return;
            }
            let pos = sc.vadjustment().value();
            widgets::clear_box(&holder);
            holder.append(&content(&win, &idc, &page));
            let adj = sc.vadjustment();
            glib::idle_add_local_once(move || adj.set_value(pos));
        })
    };
    fill();
    // Rebuilt when the device's state changes, but never under a finger on a slider.
    let waiting = Rc::new(Cell::new(false));
    {
        let (f2, waiting) = (fill.clone(), waiting.clone());
        let last = Rc::new(std::cell::RefCell::new(devices::state(&idc)));
        let i2 = idc.clone();
        devices::watch(&holder, move || {
            let now = devices::state(&i2);
            if *last.borrow() == now && devices::device(&i2).is_some() {
                return;
            }
            last.replace(now);
            if touched_recently() {
                if !waiting.replace(true) {
                    let (f3, w3) = (f2.clone(), waiting.clone());
                    glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
                        if touched_recently() {
                            return glib::ControlFlow::Continue;
                        }
                        w3.set(false);
                        f3();
                        glib::ControlFlow::Break
                    });
                }
                return;
            }
            f2();
        });
        let f4 = fill.clone();
        prefs::watch(&holder, move |_| f4());
    }
    let refresh = {
        let idc = idc.clone();
        widgets::icon_button("view-refresh-symbolic", t("Refresh"), move |b| {
            let (idc, b) = (idc.clone(), b.clone());
            b.set_sensitive(false);
            rt::spawn_local(async move {
                devices::ask_again();
                devices::refresh(&idc).await;
                b.set_sensitive(true);
            });
        })
    };
    header.pack_end(&refresh);
    // Reads: the device, its settings and time on; plugs keep the power reading fresh every 15 s while
    // this page is on screen.
    {
        let (idc, holder) = (idc.clone(), holder.clone());
        rt::spawn_local(async move {
            devices::refresh(&idc).await;
            devices::refresh_settings(&idc).await;
            loop {
                if holder.root().is_none() && holder.parent().is_none() {
                    break;
                }
                let st = devices::state(&idc);
                let plug = st.as_ref().and_then(|s| s.info.as_ref()).is_some_and(|i| i.is_plug());
                let visible = holder.is_mapped() && crate::ui::window::Window::current().is_some_and(|w| w.widget().is_active());
                if st.as_ref().and_then(|s| s.info.as_ref()).is_some() && !plug {
                    break;
                }
                if plug && st.as_ref().and_then(|s| s.energy_supported) != Some(false) && visible {
                    devices::refresh_energy(&idc).await;
                }
                glib::timeout_future_seconds(if visible { 15 } else { 2 }).await;
                if holder.root().is_none() {
                    break;
                }
            }
        });
    }
    let _ = waiting;
    win.push(&page);
}
