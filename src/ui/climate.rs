// SPDX-License-Identifier: GPL-3.0-only
//! A hub temperature sensor's last 24 hours, from the sensor's own record (ClimateScreen.kt).
//! Read-only.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{cairo, glib};

use crate::data::devices;
use crate::i18n::{f, t};
use crate::rt;
use crate::tapo::climate::{History, MAX_POINTS, Point, STEP};
use crate::ui::device::stat_row;
use crate::ui::energy::stat;
use crate::ui::util::{error_message, num};
use crate::ui::widgets;
use crate::ui::window::Window;

fn clock(at: i64) -> String {
    glib::DateTime::from_unix_local(at).ok().and_then(|d| d.format("%H:%M").ok()).map(|s| s.to_string()).unwrap_or_default()
}

/// What one graph shows: its title, the value of a moment, how that is written, and the smallest
/// range of its scale (a flat day still gets a readable one).
struct Kind {
    title: &'static str,
    value: fn(&Point) -> f64,
    text: Box<dyn Fn(f64) -> String>,
    min_span: f64,
}

/// Lowest and highest (or the tapped moment), then a line over the 24 hours with gaps where nothing
/// was measured.
fn chart(h: &Rc<History>, kind: Kind, selected: &Rc<Cell<Option<usize>>>, redraw: &Rc<RefCell<Vec<Rc<dyn Fn()>>>>) -> gtk::Box {
    let Kind { title, value, text, min_span } = kind;
    let points = &h.points;
    let by = |a: &&Point, b: &&Point| value(a).total_cmp(&value(b));
    let (low, high, last) = (points.iter().min_by(by).unwrap().clone(), points.iter().max_by(by).unwrap().clone(), points.last().unwrap().clone());
    let end = last.at;
    let start = end - (MAX_POINTS as i64 - 1) * STEP;
    let mid = (value(&low) + value(&high)) / 2.0;
    let span = (value(&high) - value(&low)).max(min_span);
    let (top, bottom) = (mid + span / 2.0, mid - span / 2.0);

    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["heading"]).margin_bottom(4).build());
    let tiles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.append(&tiles);
    b.append(&gtk::Label::builder().label(text(top)).xalign(0.0).css_classes(["meta"]).margin_top(8).build());
    let area = gtk::DrawingArea::builder().content_height(160).hexpand(true).build();
    area.update_property(&[gtk::accessible::Property::Label(&f("{a0} over the last 24 hours: from {a1} to {a2}. Tap the graph for the value at a moment.", &[("a0", &title), ("a1", &text(value(&low))), ("a2", &text(value(&high)))]))]);
    let (h2, sel) = (h.clone(), selected.clone());
    area.set_draw_func(move |_, cr, w, hh| {
        // Room for the line's own width and the marker at the edges.
        let (pad, w, hh) = (4.0, w as f64, hh as f64);
        let x = |p: &Point| pad + (p.at - start) as f64 / (end - start) as f64 * (w - 2.0 * pad);
        let y = |p: &Point| pad + (top - value(p)) / (top - bottom) * (hh - 2.0 * pad);
        let pal = crate::theme::palette();
        let set = |c: crate::theme::Rgb| cr.set_source_rgb(c.0 as f64, c.1 as f64, c.2 as f64);
        set(pal.raised);
        cr.set_line_width(1.0);
        for at in [0.5, hh - 0.5] {
            cr.move_to(0.0, at);
            cr.line_to(w, at);
        }
        let _ = cr.stroke();
        set(pal.accent);
        cr.set_line_width(2.0);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        for (i, p) in h2.points.iter().enumerate() {
            let follows = i > 0 && p.at - h2.points[i - 1].at <= STEP;
            if follows {
                cr.line_to(x(p), y(p));
            } else {
                // A line of no length has round ends: a measurement on its own shows as a dot.
                cr.move_to(x(p), y(p));
                cr.line_to(x(p), y(p));
            }
        }
        let _ = cr.stroke();
        if let Some(p) = sel.get().and_then(|i| h2.points.get(i)) {
            set(pal.raised);
            cr.set_line_width(1.0);
            cr.move_to(x(p), 0.0);
            cr.line_to(x(p), hh);
            let _ = cr.stroke();
            let ink = if pal.dark { 1.0 } else { 0.08 };
            cr.set_source_rgb(ink, ink, ink);
            cr.arc(x(p), y(p), 4.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    });
    let click = gtk::GestureClick::new();
    let (a2, h2, sel, all) = (area.downgrade(), h.clone(), selected.clone(), redraw.clone());
    click.connect_released(move |_, _, x, _| {
        let Some(w) = a2.upgrade().map(|a| a.width().max(1) as f64) else { return };
        let at = start + (x / w * (end - start) as f64) as i64;
        let i = (0..h2.points.len()).min_by_key(|i| (h2.points[*i].at - at).abs());
        sel.set(if sel.get() == i { None } else { i });
        for f in all.borrow().iter() {
            f();
        }
    });
    area.add_controller(click);
    b.append(&area);
    b.append(&gtk::Label::builder().label(text(bottom)).xalign(0.0).css_classes(["meta"]).build());
    // Eight hours apart, and the last quarter of an hour at the end.
    let hours = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).build();
    for i in 0..4i64 {
        let l = gtk::Label::builder().label(clock(if i == 3 { end } else { start + i * 8 * 3600 })).css_classes(["meta"]).build();
        if i > 0 {
            hours.append(&gtk::Box::builder().hexpand(true).build());
        }
        hours.append(&l);
    }
    b.append(&hours);
    // One selection for both graphs: tapping a moment shows what both were then.
    let (h2, sel, tiles, area) = (h.clone(), selected.clone(), tiles.downgrade(), area.downgrade());
    let show: Rc<dyn Fn()> = Rc::new(move || {
        let (Some(tiles), Some(area)) = (tiles.upgrade(), area.upgrade()) else { return };
        widgets::clear_box(&tiles);
        let tile = |label: &str, p: &Point| stat(label, &text(value(p)), Some(&clock(p.at)));
        tiles.append(&match sel.get().and_then(|i| h2.points.get(i)) {
            Some(p) => stat_row(tile(t("Selected"), p), tile(t("Now"), &last)),
            None => stat_row(tile(t("Lowest"), &low), tile(t("Highest"), &high)),
        });
        area.queue_draw();
    });
    show();
    redraw.borrow_mut().push(show);
    b
}

fn show(content: &gtk::Box, h: History) {
    if h.points.is_empty() {
        content.append(&widgets::text(t("The sensor has nothing recorded for the last 24 hours yet."), &["dim-label"]));
        return;
    }
    let unit = if h.fahrenheit { "°F" } else { "°C" };
    let h = Rc::new(h);
    let (selected, redraw) = (Rc::new(Cell::new(None)), Rc::new(RefCell::new(vec![])));
    content.append(&chart(&h, Kind { title: t("Temperature"), value: |p| p.temperature, text: Box::new(move |v| format!("{} {unit}", num(v, 1))), min_span: 2.0 }, &selected, &redraw));
    content.append(&chart(&h, Kind { title: t("Humidity"), value: |p| p.humidity as f64, text: Box::new(|v| format!("{} %", num(v, 0))), min_span: 10.0 }, &selected, &redraw));
}

fn load(content: &gtk::Box, id: &str, child_id: &str) {
    widgets::clear_box(content);
    content.append(&widgets::loading());
    let (weak, id, child_id) = (content.downgrade(), id.to_string(), child_id.to_string());
    rt::spawn_local(async move {
        let r = devices::climate_history(&id, &child_id).await;
        let Some(content) = weak.upgrade() else { return };
        widgets::clear_box(&content);
        match r {
            Ok(h) => show(&content, h),
            Err(e) => {
                let w = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(12).css_classes(["banner", "error"]).margin_start(0).margin_end(0).build();
                w.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
                let l = widgets::text(&error_message(&e), &[]);
                l.set_hexpand(true);
                w.append(&l);
                content.append(&w);
                let again = gtk::Button::builder().label(t("Try again")).css_classes(["flat", "accent-text"]).halign(gtk::Align::Start).build();
                let weak = content.downgrade();
                again.connect_clicked(move |_| {
                    if let Some(c) = weak.upgrade() {
                        load(&c, &id, &child_id);
                    }
                });
                content.append(&again);
            }
        }
    });
}

pub fn open(win: &Window, id: &str, child_id: &str) {
    let name = devices::state(id).and_then(|s| s.children).and_then(|k| k.into_iter().find(|c| c.device_id == child_id)).map(|c| c.nickname).filter(|n| !n.trim().is_empty());
    let body = widgets::column();
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(22).margin_start(20).margin_end(20).margin_top(6).build();
    body.append(&content);
    body.append(&widgets::text(t("Read from the sensor's own record through the hub, on your network: one value every quarter of an hour. Reading it changes nothing on the sensor or the hub. Gaps are times the sensor recorded nothing."), &["group-footer"]));
    let (page, _) = widgets::page(name.as_deref().unwrap_or(t("Last 24 hours")), &widgets::scroll(&body));
    load(&content, id, child_id);
    win.push(&page);
}
