// SPDX-License-Identifier: GPL-3.0-only
//! The Ctrl easter egg (EasterEgg.kt): flick the same device five times within four seconds and it's a
//! disco, the whole screen washed in changing colours with "Disco mode!" at the top for a moment. It never
//! changes anything.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::ui::window::Window;

pub fn disco() {
    let Some(win) = Window::current() else { return };
    // A long-press buzz as the egg starts (EggOverlay).
    crate::ui::widgets::haptic(crate::haptic::FIRM);
    let layer = gtk::Overlay::new();
    layer.set_can_target(false);
    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    let start = glib::monotonic_time();
    // Plays 2.2 s, then fades out over 0.5 s, gone at 2.8 s (EggOverlay, rememberEgg).
    let fade = |s: f64| if s > 2.2 { ((2.7 - s) / 0.5).clamp(0.0, 1.0) } else { 1.0 };
    area.set_draw_func(move |_, cr, w, h| {
        let s = (glib::monotonic_time() - start) as f64 / 1_000_000.0;
        // The whole screen washed in a colour that runs round the colour wheel one and a half times a second.
        let hue = (s * 360.0 * 1.5) % 360.0;
        let (r, g, b) = hsv(hue, 0.8, 1.0);
        cr.set_source_rgba(r, g, b, 0.28 * fade(s));
        cr.rectangle(0.0, 0.0, w as f64, h as f64);
        let _ = cr.fill();
    });
    layer.set_child(Some(&area));
    let bubble = gtk::Label::builder().label(t("🪩 Disco mode!")).css_classes(["egg"]).halign(gtk::Align::Center).valign(gtk::Align::Start).margin_top(18).margin_start(24).margin_end(24).build();
    layer.add_overlay(&bubble);
    win.overlay().add_overlay(&layer);
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let s = (glib::monotonic_time() - start) as f64 / 1_000_000.0;
        area.queue_draw();
        bubble.set_opacity(fade(s));
        if s > 2.8 {
            if let Some(o) = layer.parent().and_downcast::<gtk::Overlay>() {
                o.remove_overlay(&layer);
            }
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Compose's Color.hsv: hue in degrees, saturation and value 0..1, to red, green and blue.
fn hsv(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}
