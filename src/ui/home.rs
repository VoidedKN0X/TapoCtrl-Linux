// SPDX-License-Identifier: GPL-3.0-only
//! Home (HomeScreen.kt): every device with its state and a big on/off button, as a grid or a list, with
//! how many are on as one ring, rooms to filter by, and "Arrange" for your own order and rooms. It asks
//! every device again when TapoCtrl opens or comes back, and when you pull down at the top.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::data::devices::{self, DeviceState, SavedDevice};
use crate::data::{account, prefs};
use crate::i18n::{f, p, t};
use crate::rt;
use crate::ui::util::{self, kind_icon, status_text};
use crate::ui::widgets;
use crate::ui::window::Window;

thread_local! {
    static ARRANGING: Cell<bool> = const { Cell::new(false) };
    static ROOM: RefCell<Option<String>> = const { RefCell::new(None) };
    static REFRESHING: Cell<bool> = const { Cell::new(false) };
    /// Toggles per device in the last 4 seconds (the disco easter egg).
    static FLICKS: RefCell<Vec<(String, i64)>> = const { RefCell::new(Vec::new()) };
    /// The ring's share last shown, so a rebuild moves it on from there (animateFloatAsState).
    static RING_SHOWN: Cell<f64> = const { Cell::new(0.0) };
}

/// Back in the app: every device is asked again (reads only).
pub fn on_resume() {
    if REFRESHING.with(|r| r.replace(true)) {
        return;
    }
    rt::spawn_local(async {
        devices::refresh_all().await;
        REFRESHING.with(|r| r.set(false));
    });
}

/// The profile picture, top right; the accent badge shows the app lock is on.
pub fn avatar(win: &Window) -> gtk::Widget {
    let o = gtk::Overlay::new();
    let b = gtk::Button::builder().icon_name("avatar-default-symbolic").tooltip_text(t("You")).css_classes(["square-button"]).valign(gtk::Align::Center).build();
    o.set_child(Some(&b));
    let badge = gtk::Box::builder().css_classes(["avatar-badge"]).halign(gtk::Align::End).valign(gtk::Align::End).visible(crate::data::lock::enabled()).build();
    o.add_overlay(&badge);
    b.connect_map(move |_| badge.set_visible(crate::data::lock::enabled()));
    let w = win.clone();
    b.connect_clicked(move |_| crate::ui::you::open(&w));
    o.set_valign(gtk::Align::Center);
    o.upcast()
}

fn square(icon: &str, tooltip: &str, on: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).css_classes(["square-button"]).valign(gtk::Align::Center).build();
    b.connect_clicked(move |_| on());
    b
}

/// The big square power button: accent while on.
pub fn power_button(on: Option<bool>, enabled: bool, size: i32, click: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().icon_name("system-shutdown-symbolic").tooltip_text(t("Power")).css_classes(["power-button"]).valign(gtk::Align::Center).halign(gtk::Align::End).sensitive(enabled).build();
    b.set_size_request(size, size);
    if on == Some(true) {
        b.add_css_class("on");
    }
    b.connect_clicked(move |_| click());
    b
}

fn toggle(win: &Window, d: &SavedDevice, s: Option<&DeviceState>) {
    let Some(on) = s.and_then(|s| s.info.as_ref()).and_then(|i| i.on) else { return };
    // Easter egg: flick the same device five times within four seconds and it's a disco.
    let now = glib::monotonic_time() / 1000;
    let n = FLICKS.with(|fl| {
        let mut fl = fl.borrow_mut();
        fl.retain(|(id, at)| now - at <= 4000 && id == &d.id);
        fl.push((d.id.clone(), now));
        fl.len()
    });
    if n >= 5 {
        FLICKS.with(|fl| fl.borrow_mut().clear());
        crate::ui::egg::disco();
    }
    let (w, id) = (win.clone(), d.id.clone());
    rt::spawn_local(async move { util::toast_err(&w, devices::set_on(&id, !on).await) });
}

fn camera_mark(s: Option<&DeviceState>) -> gtk::Image {
    let privacy = s.and_then(|s| s.camera.as_ref()).and_then(|c| c.privacy);
    let img = gtk::Image::from_icon_name(if privacy == Some(true) { "camera-disabled-symbolic" } else { "camera-video-symbolic" });
    img.set_pixel_size(28);
    img.set_tooltip_text(Some(if privacy == Some(true) { t("Privacy on") } else { t("Camera") }));
    img.set_valign(gtk::Align::Center);
    let active = privacy == Some(false) && s.is_some_and(|s| s.error.is_none());
    img.add_css_class(if active { "accent-text" } else { "muted" });
    img
}

fn tile(win: &Window, d: &SavedDevice, s: Option<&DeviceState>, compact: bool) -> gtk::Widget {
    let (mut status, active) = status_text(s);
    // For checking on a device: TAPOCTRL_TILE_STATUS=<text> shows that state on every tile.
    if let Ok(v) = crate::test_env("TAPOCTRL_TILE_STATUS") {
        status = v;
    }
    let can_toggle = s.is_some_and(|s| s.error.is_none() && s.info.as_ref().and_then(|i| i.on).is_some());
    let on = s.and_then(|s| s.info.as_ref()).and_then(|i| i.on);
    let icon = gtk::Image::from_icon_name(kind_icon(d.kind(s)));
    icon.set_pixel_size(24);
    icon.add_css_class(if active { "accent-text" } else { "muted" });
    icon.set_valign(if compact { gtk::Align::Start } else { gtk::Align::Center });
    let control: gtk::Widget = if d.is_camera() {
        camera_mark(s).upcast()
    } else {
        let (w, d2, s2) = (win.clone(), d.clone(), s.cloned());
        power_button(on, can_toggle, if compact { 56 } else { 64 }, move || toggle(&w, &d2, s2.as_ref())).upcast()
    };
    let name = gtk::Label::builder().label(d.label(s)).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(if widgets::large_text() { 4 } else { 2 }).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["card-title"]).build();
    let tag = widgets::status_tag(&status, if active { "accent-text" } else { "muted" });
    tag.set_halign(gtk::Align::Start);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    if compact {
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        icon.set_hexpand(true);
        icon.set_halign(gtk::Align::Start);
        top.append(&icon);
        top.append(&control);
        b.append(&top);
        name.set_margin_top(8);
        b.append(&name);
        b.append(&tag);
    } else {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        row.append(&icon);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
        col.set_hexpand(true);
        name.set_lines(1);
        col.append(&name);
        let model = s.and_then(|s| s.info.as_ref().map(|i| i.model.clone())).filter(|m| !m.is_empty()).unwrap_or_else(|| d.model.clone());
        let sub: Vec<String> = [model, d.ip.clone()].into_iter().filter(|x| !x.trim().is_empty()).collect();
        col.append(&gtk::Label::builder().label(sub.join(" · ")).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["meta"]).build());
        tag.set_margin_top(4);
        col.append(&tag);
        row.append(&col);
        row.append(&control);
        b.append(&row);
    }
    let (w, d2) = (win.clone(), d.clone());
    let c = widgets::card(&b, Some(Box::new(move || if d2.is_camera() { crate::ui::camera::open(&w, &d2.id) } else { crate::ui::device::open(&w, &d2.id) })));
    if compact {
        c.set_margin_start(0);
        c.set_margin_end(0);
        c.set_hexpand(true);
    }
    c
}

/// "Enter your Tapo account" (AccountPrompt): the label, what to do and why, and the button that
/// opens the account page. The button is its one control; the text alone read like a heading.
fn account_prompt(win: &Window) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 14);
    b.add_css_class("hero");
    b.set_margin_start(20);
    b.set_margin_end(20);
    b.set_margin_top(4);
    b.set_margin_bottom(4);
    b.append(&gtk::Label::builder().label(t("Tapo account")).xalign(0.0).css_classes(["hero-label"]).build());
    b.append(&gtk::Label::builder().label(t("Enter your Tapo account")).xalign(0.0).wrap(true).css_classes(["hero-title"]).build());
    b.append(&gtk::Label::builder().label(t("Your devices only answer to the account they were set up with. Enter it once; it stays on this phone.")).xalign(0.0).wrap(true).build());
    let w = win.clone();
    let go = widgets::cta(t("Enter account"), Some("dialog-password-symbolic"), move |_| crate::ui::account::open(&w));
    go.set_halign(gtk::Align::Start);
    b.append(&go);
    b.upcast()
}

/// PulseRingHero: how many devices are on inside a glowing ring lit for their share of all devices,
/// "of N devices" under it.
fn hero(list: &[SavedDevice], states: &std::collections::HashMap<String, DeviceState>) -> gtk::Widget {
    let on = list.iter().filter(|d| states.get(&d.id).and_then(|s| s.info.as_ref()).and_then(|i| i.on) == Some(true)).count();
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
    inner.append(&gtk::Label::builder().label(on.to_string()).css_classes(["ring-number"]).build());
    inner.append(&gtk::Label::builder().label(t("Devices on")).justify(gtk::Justification::Center).wrap(true).lines(2).css_classes(if widgets::large_text() { vec!["ring-label", "small"] } else { vec!["ring-label"] }).build());
    let frac = if list.is_empty() { 0.0 } else { on as f64 / list.len() as f64 };
    let from = RING_SHOWN.with(|r| r.replace(frac));
    let b = gtk::Box::new(gtk::Orientation::Vertical, 14);
    b.add_css_class("ring-hero");
    b.append(&widgets::ring(from, frac, &inner));
    b.append(&gtk::Label::builder().label(f("of {a0} devices", &[("a0", &list.len())])).justify(gtk::Justification::Center).wrap(true).css_classes(["ring-line"]).build());
    b.upcast()
}

/// Pick a room you already use, no room, or name a new one. Nothing is sent to the device.
pub fn pick_room(win: &Window, d: &SavedDevice, rooms: &[String]) {
    let mut options = vec![("\u{0}none".to_string(), t("No room").to_string())];
    options.extend(rooms.iter().map(|r| (r.clone(), r.clone())));
    options.push(("\u{0}new".to_string(), t("New room…").to_string()));
    let current = if d.room.is_empty() { "\u{0}none".to_string() } else { d.room.clone() };
    let (w, id) = (win.clone(), d.id.clone());
    widgets::choose(win, t("Room"), None, options, Some(current), move |v| match v.as_str() {
        "\u{0}none" => devices::set_room(&id, ""),
        "\u{0}new" => {
            let id = id.clone();
            widgets::ask_text(&w, t("New room"), None, t("Room"), "", t("Save"), widgets::some_text, move |name| devices::set_room(&id, &name));
        }
        other => devices::set_room(&id, other),
    });
}

fn arrange_row(win: &Window, d: &SavedDevice, s: Option<&DeviceState>, i: usize, n: usize, rooms: &[String]) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
    col.set_hexpand(true);
    col.append(&gtk::Label::builder().label(d.label(s)).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["card-title"]).build());
    col.append(&gtk::Label::builder().label(if d.room.is_empty() { t("No room").to_string() } else { d.room.clone() }).xalign(0.0).css_classes(["meta"]).build());
    row.append(&col);
    let (w, d2, r2) = (win.clone(), d.clone(), rooms.to_vec());
    row.append(&square("tapo-room-symbolic", t("Room"), move || pick_room(&w, &d2, &r2)));
    let id = d.id.clone();
    let up = square("go-up-symbolic", t("Move up"), move || devices::move_device(&id, -1));
    up.set_sensitive(i > 0);
    row.append(&up);
    let id = d.id.clone();
    let down = square("go-down-symbolic", t("Move down"), move || devices::move_device(&id, 1));
    down.set_sensitive(i + 1 < n);
    row.append(&down);
    widgets::card(&row, None)
}

fn content(win: &Window, refresh_holder: &gtk::Box) -> gtk::Box {
    let body = widgets::column();
    let list = devices::devices();
    let states = devices::states();
    let s = prefs::load();
    let arranging = ARRANGING.with(|a| a.get()) && list.len() > 1;
    let n = list.len() as i64;
    let label = widgets::label(&if list.is_empty() { String::new() } else { p("{a0} device", "{a0} devices", n, &[("a0", &n)]) });
    label.set_margin_start(20);
    label.set_visible(!list.is_empty());
    body.append(&label);
    body.append(&widgets::tab_title(t("Devices")));
    body.append(refresh_holder);
    if !devices::loaded() {
        // The saved list is still being read: nothing yet, instead of "no devices" for a moment.
        if devices::waiting() {
            let (icon, title) = ("system-lock-screen-symbolic", t("Waiting for the keyring"));
            body.append(&if devices::silent() {
                widgets::empty_with_button(icon, title, Some(t("This phone's keyring isn't answering, and it keeps the key to your device list. Nothing is lost: TapoCtrl goes on by itself when the keyring answers.")), t("Try again"), devices::retry)
            } else {
                // (Its password question is up.)
                widgets::empty(icon, title, Some(t("It keeps the key to your device list and hasn't answered yet. Nothing is lost: TapoCtrl goes on by itself when it answers.")))
            });
        }
        return body;
    }
    if devices::unreadable() {
        // Encrypted and can't be opened. Nothing was deleted or changed.
        let sp = widgets::empty_with_button("system-lock-screen-symbolic", t("Can't open your device list"), Some(t("Your device list is stored encrypted on this phone, and the key that opens it is missing from the phone's secure storage or no longer matches. Nothing has been deleted or changed, on this phone or on your devices. Try again first; restarting the phone can help too.")), t("Try again"), devices::retry);
        body.append(&sp);
        let start = gtk::Button::builder().label(t("Start empty")).css_classes(["flat"]).halign(gtk::Align::Center).build();
        let w = win.clone();
        start.connect_clicked(move |_| {
            widgets::confirm(&w, t("Start with an empty device list?"), Some(t("Only do this if trying again doesn't help. The list that can't be opened is kept aside on this phone, not deleted, but TapoCtrl won't show it. You can then add your devices again; your Tapo account and the devices themselves aren't changed.")), t("Start empty"), true, || rt::spawn_local(devices::start_empty(true)));
        });
        body.append(&start);
        return body;
    }
    if list.is_empty() {
        if !account::saved() {
            body.append(&account_prompt(win));
        }
        let w = win.clone();
        body.append(&widgets::empty_with_button("emoji-objects-symbolic", t("No devices yet"), Some(t("Add your Tapo plugs and bulbs by their address, or scan your Wi-Fi network for them.")), t("Add a device"), move || crate::ui::add::open(&w)));
        return body;
    }
    let mut rooms: Vec<String> = list.iter().map(|d| d.room.clone()).filter(|r| !r.trim().is_empty()).collect();
    rooms.sort_by_key(|r| r.to_lowercase());
    rooms.dedup();
    let room = ROOM.with(|r| r.borrow().clone()).filter(|r| rooms.contains(r));
    if !arranging {
        body.append(&hero(&list, &states));
    }
    if !account::saved() {
        body.append(&account_prompt(win));
    }
    if arranging {
        let hint = widgets::text(t("Move devices up or down and put them in rooms. This is kept on this phone only; nothing is sent to the devices."), &["dim-label", "caption"]);
        hint.set_margin_start(20);
        hint.set_margin_end(20);
        hint.set_margin_bottom(6);
        body.append(&hint);
        for (i, d) in list.iter().enumerate() {
            body.append(&arrange_row(win, d, states.get(&d.id), i, list.len(), &rooms));
        }
        return body;
    }
    if !rooms.is_empty() {
        let mut items = vec![(None, t("All").to_string())];
        items.extend(rooms.iter().map(|r| (Some(r.clone()), r.clone())));
        body.append(&widgets::chips(items, Some(room.clone()), |r| {
            ROOM.with(|x| x.replace(r));
            crate::ui::home::rebuild();
        }));
    }
    let shown: Vec<&SavedDevice> = list.iter().filter(|d| room.as_ref().is_none_or(|r| &d.room == r)).collect();
    if s.grid {
        let grid = gtk::Grid::builder().column_spacing(12).row_spacing(12).column_homogeneous(true).margin_start(20).margin_end(20).margin_top(6).build();
        for (i, d) in shown.iter().enumerate() {
            grid.attach(&tile(win, d, states.get(&d.id), true), (i % 2) as i32, (i / 2) as i32, 1, 1);
        }
        body.append(&grid);
    } else {
        for d in shown {
            body.append(&tile(win, d, states.get(&d.id), false));
        }
    }
    body
}

thread_local! {
    static REBUILD: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Rebuilds Home now (a room chip, the layout or the order changed).
pub fn rebuild() {
    if let Some(f) = REBUILD.with(|r| r.borrow().clone()) {
        f();
    }
}

pub fn page(win: &Window) -> adw::NavigationPage {
    let header = adw::HeaderBar::builder().css_classes(["home-bar"]).build();
    header.set_show_title(false);
    header.set_show_back_button(false);
    let wm = widgets::wordmark();
    header.pack_start(&wm);
    header.pack_end(&avatar(win));
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    header.pack_end(&actions);
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let spinner = adw::Spinner::builder().halign(gtk::Align::Center).margin_top(6).margin_bottom(6).visible(false).build();
    let refresh_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    refresh_holder.append(&spinner);
    let sc = widgets::scroll(&holder);
    let fill: Rc<dyn Fn()> = {
        let (win, holder, actions, sc, refresh_holder) = (win.clone(), holder.clone(), actions.clone(), sc.clone(), refresh_holder.clone());
        Rc::new(move || {
            let pos = sc.vadjustment().value();
            widgets::clear_box(&holder);
            if let Some(p) = refresh_holder.parent() {
                if let Ok(b) = p.downcast::<gtk::Box>() {
                    b.remove(&refresh_holder);
                }
            }
            holder.append(&content(&win, &refresh_holder));
            let adj = sc.vadjustment();
            glib::idle_add_local_once(move || adj.set_value(pos));
            // Header actions: arrange, grid or list, add.
            widgets::clear_box(&actions);
            let list = devices::devices();
            let arranging = ARRANGING.with(|a| a.get()) && list.len() > 1;
            if list.len() > 1 {
                actions.append(&square(if arranging { "object-select-symbolic" } else { "tapo-arrange-symbolic" }, if arranging { t("Done") } else { t("Arrange devices") }, || {
                    ARRANGING.with(|a| a.set(!a.get()));
                    rebuild();
                }));
            }
            if !list.is_empty() && !arranging {
                let grid = prefs::load().grid;
                actions.append(&square(if grid { "view-list-symbolic" } else { "view-grid-symbolic" }, if grid { t("Show as list") } else { t("Show as grid") }, || {
                    prefs::update(|p| p.grid = !p.grid);
                    rebuild();
                }));
            }
            // Not while the saved list can't be opened: nothing could be saved next to it.
            if devices::loaded() && !devices::unreadable() {
                let w = win.clone();
                actions.append(&square("list-add-symbolic", t("Add a device"), move || crate::ui::add::open(&w)));
            }
        })
    };
    REBUILD.with(|r| r.replace(Some(fill.clone())));
    // For checking screens: TAPOCTRL_ARRANGE=1 opens Home in "Arrange devices".
    if crate::test_env("TAPOCTRL_ARRANGE").is_ok() {
        ARRANGING.with(|a| a.set(true));
    }
    fill();
    {
        let f2 = fill.clone();
        devices::watch(&holder, move || f2());
        let f3 = fill.clone();
        prefs::watch(&holder, move |_| f3());
    }
    // Pull down at the top: every device is asked again.
    {
        let spinner = spinner.clone();
        crate::ui::pull::on_pull(&sc, move || {
            if REFRESHING.with(|r| r.replace(true)) {
                return;
            }
            devices::ask_again();
            spinner.set_visible(true);
            let sp = spinner.clone();
            rt::spawn_local(async move {
                devices::refresh_all().await;
                REFRESHING.with(|r| r.set(false));
                sp.set_visible(false);
            });
        });
    }
    // The list was read: ask every device (Android: on start and resume).
    {
        let started = Rc::new(Cell::new(false));
        devices::watch(&sc, move || {
            if devices::loaded() && !started.replace(true) {
                on_resume();
            }
        });
    }
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&sc));
    // For checking screens on a device: TAPOCTRL_PAGE=you|settings|add|account|device/1|…
    if let Ok(p) = crate::test_env("TAPOCTRL_PAGE") {
        let w = win.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
            for one in p.split(',') {
                crate::ui::open_target(&w, one);
            }
        });
    }
    // For checking layouts on a device: TAPOCTRL_WIDTHS=1 prints the widgets that ask for more than a
    // 360 px phone has.
    if crate::test_env("TAPOCTRL_WIDTHS").is_ok() {
        let w = win.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(5000), move || {
            fn walk(w: &gtk::Widget, depth: usize) {
                let (min, _, _, _) = w.measure(gtk::Orientation::Horizontal, -1);
                if min <= 300 {
                    return;
                }
                eprintln!("{}{} {} {:?} {:?}", " ".repeat(depth), w.type_().name(), min, w.css_classes(), w.downcast_ref::<gtk::Label>().map(|l| l.label()));
                let mut c = w.first_child();
                while let Some(ch) = c {
                    walk(&ch, depth + 1);
                    c = ch.next_sibling();
                }
            }
            walk(w.widget().upcast_ref(), 0);
        });
    }
    if let Some(px) = crate::test_env("TAPOCTRL_SCROLL").ok().and_then(|v| v.parse::<f64>().ok()) {
        let w = win.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(3000), move || {
            fn find(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
                if let Some(s) = w.downcast_ref::<gtk::ScrolledWindow>() {
                    if s.vscrollbar_policy() != gtk::PolicyType::Never && s.is_mapped() {
                        return Some(s.clone());
                    }
                }
                let mut c = w.first_child();
                while let Some(ch) = c {
                    if let Some(s) = find(&ch) {
                        return Some(s);
                    }
                    c = ch.next_sibling();
                }
                None
            }
            if let Some(page) = w.nav().visible_page() {
                if let Some(sc) = find(page.upcast_ref()) {
                    sc.vadjustment().set_value(px);
                }
            }
        });
    }
    // TAPOCTRL_TEST_SOAK=<secs> (test builds): every few seconds the next tab or screen, for long runs.
    #[cfg(feature = "testhooks")]
    {
        let steps = ["device/0", "device/1", "energy/0", "info/0", "firmware/0", "device/2", "camera/7", "you", "settings", "add", "account", "device/3", "device/4", "device/5", "energy/1", "device/6"]
            .into_iter()
            .map(|t| {
                let w = win.clone();
                (t, std::rc::Rc::new(move || crate::ui::open_target(&w, t)) as std::rc::Rc<dyn Fn()>)
            })
            .collect();
        crate::ui::soak::start(win.widget(), "TAPOCTRL_TEST_SOAK", "TAPOCTRL_TEST_FONT", steps);
        // TAPOCTRL_TEST_FRAMES=12: after 12 s, scrolls the longest visible list for 4 s and prints the frame times.
        crate::ui::frametest::schedule(win.widget(), "TAPOCTRL_TEST_FRAMES");
    }
    adw::NavigationPage::builder().title("TapoCtrl").tag("home").child(&tv).build()
}
