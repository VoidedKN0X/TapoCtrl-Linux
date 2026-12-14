// SPDX-License-Identifier: GPL-3.0-only
//! The Ctrl easter egg (EasterEgg.kt): flick the same device five times within four seconds and it's a
//! disco, a burst of colour over the whole screen with "Disco mode!" at the top for a moment. It never
//! changes anything.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::ui::window::Window;

pub fn disco() {
    let Some(win) = Window::current() else { return };
    let layer = gtk::Overlay::new();
    layer.set_can_target(false);
    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    let start = glib::monotonic_time();
    area.set_draw_func(move |_, cr, w, h| {
        let s = (glib::monotonic_time() - start) as f64 / 1_000_000.0;
        let fade = if s > 2.4 { ((3.0 - s) / 0.6).max(0.0) } else { 1.0 };
        // Spotlights turning around the middle, each in its own colour.
        let colours = [(1.0, 0.2, 0.6), (0.2, 0.8, 1.0), (1.0, 0.85, 0.1), (0.4, 1.0, 0.4), (0.7, 0.4, 1.0), (1.0, 0.5, 0.1)];
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.5);
        let r = (w.max(h) as f64) * 0.9;
        for (i, c) in colours.iter().enumerate() {
            let a = s * 2.2 + i as f64 * std::f64::consts::TAU / colours.len() as f64;
            cr.move_to(cx, cy);
            cr.arc(cx, cy, r, a, a + 0.35);
            cr.close_path();
            cr.set_source_rgba(c.0, c.1, c.2, 0.28 * fade);
            let _ = cr.fill();
        }
        // The mirror ball.
        cr.arc(cx, cy, 26.0, 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(0.85, 0.85, 0.9, 0.9 * fade);
        let _ = cr.fill();
    });
    layer.set_child(Some(&area));
    let bubble = gtk::Label::builder().label(t("🪩 Disco mode!")).css_classes(["egg"]).halign(gtk::Align::Center).valign(gtk::Align::Start).margin_top(60).build();
    layer.add_overlay(&bubble);
    win.overlay().add_overlay(&layer);
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let s = (glib::monotonic_time() - start) as f64 / 1_000_000.0;
        area.queue_draw();
        bubble.set_opacity(if s > 2.4 { ((3.0 - s) / 0.6).max(0.0) } else { 1.0 });
        if s > 3.0 {
            if let Some(o) = layer.parent().and_downcast::<gtk::Overlay>() {
                o.remove_overlay(&layer);
            }
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}
