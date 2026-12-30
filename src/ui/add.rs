// SPDX-License-Identifier: GPL-3.0-only
//! Add a device (AddDeviceScreen.kt) by its address, or scan for Tapo devices: this phone's Wi-Fi /24
//! (also with a VPN on), or a range you type (for a network reached through a VPN such as a Tailscale
//! subnet route). Scanning only reads. A camera is added only after you confirm its certificate.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;

use crate::data::devices::{self, AddResult};
use crate::data::prefs;
use crate::i18n::{f, t};
use crate::net::{lan, local};
use crate::rt;
use crate::tapo::discovery::{self, Found};
use crate::tapo::scan_range::{Parsed, ScanRange};
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

struct Screen {
    win: Window,
    page: adw::NavigationPage,
    message: gtk::Box,
    message_text: gtk::Label,
    adding: Cell<bool>,
    scanning: Cell<bool>,
    scanned: Cell<bool>,
    scan_id: Cell<u32>,
    stop: RefCell<Option<Arc<AtomicBool>>>,
    progress: Cell<(usize, usize)>,
    found: RefCell<Vec<Found>>,
    scan_group: Group,
}

fn show_message(s: &Rc<Screen>, text: Option<String>) {
    s.message.set_visible(text.is_some());
    s.message_text.set_label(text.as_deref().unwrap_or(""));
}

fn handle(s: &Rc<Screen>, r: AddResult, address: &str, from_scan: bool) {
    match r {
        AddResult::Added(_) => {
            s.win.toast(&f("Added {a0}", &[("a0", &address)]));
            if !from_scan {
                s.win.close_page(&s.page);
            } else {
                render_scan(s);
            }
        }
        AddResult::AlreadyAdded => show_message(s, Some(t("This device is already in your list.").into())),
        AddResult::NotLocal => show_message(s, Some(t("That isn't an address on your home network. TapoCtrl only connects to private addresses such as 192.168.x.x or 10.x.x.x.").into())),
        AddResult::NoAnswer => show_message(s, Some(f("Nothing answered at {a0}. Check the address and that the device is on.", &[("a0", &address)]))),
        AddResult::CameraNoAnswer(ip) => show_message(s, Some(f("The scan found a camera at {a0}, but it didn't answer on HTTPS (port 443). Check that it's on and that this phone can reach it.", &[("a0", &ip)]))),
        // A camera: its certificate's fingerprint, added only once you confirm.
        AddResult::ConfirmCertificate { ip, fingerprint, hint } => confirm_certificate(s, ip, fingerprint, hint, from_scan),
    }
}

fn add(s: &Rc<Screen>, address: String, hint: Option<Found>) {
    if s.adding.replace(true) {
        return;
    }
    show_message(s, None);
    let s = s.clone();
    let from_scan = hint.is_some();
    rt::spawn_local(async move {
        let r = devices::add(&address, hint).await;
        s.adding.set(false);
        handle(&s, r, &address, from_scan);
    });
}

fn confirm_certificate(s: &Rc<Screen>, ip: String, fingerprint: String, hint: Option<Found>, from_scan: bool) {
    let d = adw::AlertDialog::new(Some(t("Check the camera's certificate")), None);
    d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
    let b = gtk::Box::new(gtk::Orientation::Vertical, 10);
    b.append(&widgets::text(&f("The camera at {a0} made its own HTTPS certificate, so no authority vouches for it. Its SHA-256 fingerprint is:", &[("a0", &ip)]), &[]));
    let fp = widgets::text(&fingerprint, &["fingerprint"]);
    fp.set_selectable(true);
    b.append(&fp);
    b.append(&widgets::text(t("Confirm only on your own home network. TapoCtrl then trusts only this exact certificate for this camera, and stops with a warning if it ever changes."), &["dim-label", "caption"]));
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("trust", t("Trust and add"))]);
    d.set_response_appearance("trust", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    let s2 = s.clone();
    d.connect_response(None, move |_, r| {
        if r != "trust" || s2.adding.replace(true) {
            return;
        }
        let (s3, ip, fp, hint) = (s2.clone(), ip.clone(), fingerprint.clone(), hint.clone());
        rt::spawn_local(async move {
            let r = devices::add_camera(&ip, &fp, hint).await;
            s3.adding.set(false);
            let added = match &r {
                AddResult::Added(d) => Some(d.clone()),
                _ => None,
            };
            handle(&s3, r, &ip, from_scan);
            if let Some(d) = added {
                confirm_picture(&s3.win, &d);
            }
        });
    });
    d.present(Some(s.win.widget()));
}

/// After a camera was added: its live picture, to see that it is the camera you meant, with
/// "Keep it" and "Not this one, remove it". Closing the dialog keeps the camera.
fn confirm_picture(win: &Window, d: &devices::SavedDevice) {
    let live = crate::ui::live::Live::new(win, &d.ip);
    live.root.set_margin_start(0);
    live.root.set_margin_end(0);
    live.root.set_size_request(260, 150);
    if let Some(f) = live.root.child() {
        f.set_size_request(260, 146);
    }
    let dlg = adw::AlertDialog::new(Some(t("Is this the right camera?")), Some(t("This is what the camera you added sees right now.")));
    dlg.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
    dlg.set_extra_child(Some(&live.root));
    dlg.add_responses(&[("remove", t("Not this one, remove it")), ("keep", t("Keep it"))]);
    dlg.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dlg.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
    dlg.set_default_response(Some("keep"));
    dlg.set_close_response("keep");
    let id = d.id.clone();
    let (l2, id2) = (live.clone(), id.clone());
    rt::spawn_local(async move {
        devices::refresh(&id2).await;
        let st = devices::state(&id2).unwrap_or_default();
        // Not known (the camera didn't say): try anyway, the picture or its message tells.
        l2.set_privacy(Some(st.camera.as_ref().and_then(|c| c.privacy).unwrap_or(false)));
    });
    let w = win.clone();
    dlg.connect_response(None, move |_, r| {
        // The picture stops with the dialog.
        let _keep_alive_until_now = &live;
        if r == "remove" {
            w.toast(if devices::remove(&id) { t("Camera removed") } else { devices::not_removed() });
        }
    });
    dlg.present(Some(win.widget()));
}

/// Scans `targets`: only reads (the discovery packet and the KLAP probe).
fn start_scan(s: &Rc<Screen>, targets: Vec<std::net::Ipv4Addr>, broadcast: Option<std::net::Ipv4Addr>, timing: discovery::Timing) {
    if s.scanning.replace(true) {
        return;
    }
    let id = s.scan_id.get() + 1;
    s.scan_id.set(id);
    s.scanned.set(false);
    s.found.borrow_mut().clear();
    s.progress.set((0, targets.len()));
    let stop = Arc::new(AtomicBool::new(false));
    s.stop.replace(Some(stop.clone()));
    render_scan(s);
    enum Msg {
        Progress(usize, usize),
        Found(Found),
    }
    let (tx, rx) = async_channel::unbounded::<Msg>();
    let (tx1, tx2) = (tx.clone(), tx);
    let progress: Arc<dyn Fn(usize, usize) + Send + Sync> = Arc::new(move |d, t| {
        let _ = tx1.try_send(Msg::Progress(d, t));
    });
    let found: Arc<dyn Fn(Found) + Send + Sync> = Arc::new(move |f| {
        let _ = tx2.try_send(Msg::Found(f));
    });
    {
        let s = s.clone();
        rt::spawn_local(async move {
            while let Ok(m) = rx.recv().await {
                // Answers from a stopped scan aren't shown under the next one.
                if s.scan_id.get() != id {
                    continue;
                }
                match m {
                    Msg::Progress(d, t) => s.progress.set((d, t)),
                    Msg::Found(f) => {
                        let mut list = s.found.borrow_mut();
                        match list.iter_mut().find(|x| x.ip == f.ip) {
                            Some(x) => *x = f,
                            None => list.push(f),
                        }
                        list.sort_by_key(|x| discovery::ip_sort_key(&x.ip));
                    }
                }
                render_scan(&s);
            }
        });
    }
    let s = s.clone();
    rt::spawn_local(async move {
        let all = devices::blocking(move || discovery::scan(targets, broadcast, timing, stop, progress, found)).await;
        if s.scan_id.get() == id {
            devices::update_addresses(&all).await;
            s.scanning.set(false);
            s.scanned.set(true);
            s.stop.replace(None);
            render_scan(&s);
        }
    });
}

fn stop_scan(s: &Rc<Screen>) {
    if let Some(st) = s.stop.take() {
        st.store(true, Ordering::SeqCst);
    }
    s.scan_id.set(s.scan_id.get() + 1);
    s.scanning.set(false);
    s.scanned.set(true);
    render_scan(s);
}

/// The phone's own Wi-Fi /24 (also with a VPN on); without Wi-Fi, a range instead.
fn scan_wifi(s: &Rc<Screen>) {
    match local::wifi_address() {
        Some(me) => start_scan(s, discovery::subnet(me), Some(discovery::broadcast_of(me)), discovery::WIFI),
        None => range_dialog(s),
    }
}

/// Asks for the range to scan, such as 192.168.0.0/24, and checks it (private, at most a /22).
fn range_dialog(s: &Rc<Screen>) {
    let p = prefs::load();
    let initial = if p.scan_range.is_empty() { local::wifi_address().map(|me| { let o = me.octets(); format!("{}.{}.{}.0/24", o[0], o[1], o[2]) }).unwrap_or_default() } else { p.scan_range };
    let d = adw::AlertDialog::new(Some(t("Scan a network range")), Some(t("Type the network your Tapo devices are on, such as 192.168.0.0/24 (at most a /22, 1022 addresses; private ranges only). Away from home this works only through a VPN with a route to that network, such as a Tailscale subnet route. TP-Link's discovery broadcast doesn't cross a VPN, so TapoCtrl asks each address on its own; that takes a little longer.")));
    let entry = adw::EntryRow::builder().title(t("Network range")).text(&initial).build();
    crate::ui::hint::fits(&entry);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&entry);
    let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption"]).margin_top(6).build();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.append(&list);
    b.append(&note);
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("scan", t("Scan"))]);
    d.set_response_appearance("scan", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    let update = {
        let (d, note) = (d.clone(), note.clone());
        move |text: &str| {
            let parsed = ScanRange::parse(text);
            let (msg, err) = match &parsed {
                Parsed::Ok(r) => (f("{a0} addresses", &[("a0", &r.size())]), false),
                Parsed::Invalid if text.trim().is_empty() => (String::new(), false),
                Parsed::Invalid => (t("Type a range as address/prefix, such as 192.168.0.0/24.").into(), true),
                Parsed::TooLarge => (t("That range is too large: at most a /22 (1022 addresses), such as 192.168.0.0/22.").into(), true),
                Parsed::NotPrivate => (t("Only private ranges: 10.x.x.x, 172.16–31.x.x, 192.168.x.x or 100.64–127.x.x.").into(), true),
            };
            note.set_label(&msg);
            if err { note.add_css_class("error-text") } else { note.remove_css_class("error-text") }
            note.set_visible(!msg.is_empty());
            d.set_response_enabled("scan", matches!(parsed, Parsed::Ok(_)));
        }
    };
    update(&initial);
    entry.connect_changed(move |e| {
        let filtered: String = e.text().chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '/').take(18).collect();
        if filtered != e.text().as_str() {
            e.set_text(&filtered);
            return;
        }
        update(&filtered);
    });
    {
        let d2 = d.clone();
        entry.connect_entry_activated(move |_| {
            if d2.is_response_enabled("scan") {
                d2.emit_by_name::<()>("response", &[&"scan"]);
                d2.close();
            }
        });
    }
    let s2 = s.clone();
    d.connect_response(None, move |_, r| {
        if r != "scan" {
            return;
        }
        if let Parsed::Ok(range) = ScanRange::parse(&entry.text()) {
            let text = range.text();
            prefs::update(|p| p.scan_range = text);
            start_scan(&s2, range.hosts(), None, discovery::RANGE);
        }
    });
    d.present(Some(s.win.widget()));
}

fn render_scan(s: &Rc<Screen>) {
    let g = &s.scan_group;
    g.clear();
    let me = local::wifi_address();
    let scanning = s.scanning.get();
    let sub = match me {
        Some(ip) => {
            let o = ip.octets();
            f("Looks at {a0}", &[("a0", &format!("{}.{}.{}.1–254", o[0], o[1], o[2]))])
        }
        None => t("Not on Wi-Fi. Tap to scan a network range instead.").into(),
    };
    let s2 = s.clone();
    let r = if scanning { widgets::row(t("Scan network"), Some(&sub), Some("network-wireless-symbolic")) } else { widgets::nav_row(t("Scan network"), Some(&sub), Some("network-wireless-symbolic"), move || scan_wifi(&s2)) };
    g.add(&r);
    let p = prefs::load();
    let rsub = if p.scan_range.is_empty() { t("For a network you reach through a VPN, such as 192.168.0.0/24").to_string() } else { f("Last range: {a0}", &[("a0", &p.scan_range)]) };
    let s2 = s.clone();
    let r = if scanning { widgets::row(t("Scan a network range"), Some(&rsub), Some("network-wired-symbolic")) } else { widgets::nav_row(t("Scan a network range"), Some(&rsub), Some("network-wired-symbolic"), move || range_dialog(&s2)) };
    g.add(&r);
    if scanning {
        let (done, total) = s.progress.get();
        let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
        b.set_margin_start(20);
        b.set_margin_end(20);
        b.set_margin_top(12);
        b.set_margin_bottom(8);
        b.append(&widgets::progress(if total > 0 { done as f64 / total as f64 } else { 0.0 }, "accent"));
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.append(&gtk::Label::builder().label(f("{a0} of {a1} addresses asked", &[("a0", &done), ("a1", &total)])).xalign(0.0).hexpand(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).css_classes(["dim-label", "caption"]).build());
        let stop = gtk::Button::builder().label(t("Stop")).css_classes(["flat", "accent-text"]).build();
        let s2 = s.clone();
        stop.connect_clicked(move |_| stop_scan(&s2));
        line.append(&stop);
        b.append(&line);
        g.add(&gtk::ListBoxRow::builder().activatable(false).child(&b).build());
    }
    let saved = devices::devices();
    for fd in s.found.borrow().iter() {
        let is_saved = saved.iter().any(|d| d.ip == fd.ip || fd.mac.as_ref().is_some_and(|m| d.mac.eq_ignore_ascii_case(m)));
        let mut parts = vec![fd.ip.clone()];
        if let Some(ty) = &fd.kind_type {
            parts.push(ty.trim_start_matches("SMART.").to_lowercase());
        }
        if fd.camera() {
            parts.push(t("camera").into());
        } else if fd.legacy() {
            parts.push(t("older firmware").into());
        }
        let r = widgets::row(fd.model.as_deref().unwrap_or(t("Tapo device")), Some(&parts.join(" · ")), Some(if fd.camera() { "camera-video-symbolic" } else { "network-workgroup-symbolic" }));
        if is_saved {
            let img = gtk::Image::from_icon_name("object-select-symbolic");
            img.set_tooltip_text(Some(t("Added")));
            img.add_css_class("accent-text");
            r.add_suffix(&img);
        } else {
            let b = gtk::Button::builder().label(t("Add")).css_classes(["flat", "accent-text"]).valign(gtk::Align::Center).sensitive(!s.adding.get()).build();
            let (s2, f2) = (s.clone(), fd.clone());
            b.connect_clicked(move |_| add(&s2, f2.ip.clone(), Some(f2.clone())));
            r.add_suffix(&b);
        }
        g.add(&r);
    }
    if s.scanned.get() && !scanning && s.found.borrow().is_empty() {
        g.add(&widgets::row(t("No Tapo devices found"), Some(t("Devices on another network or a guest Wi-Fi can't be found from here")), None));
    }
}

pub fn open(win: &Window) {
    open_with(win, None);
}

/// The page, with `address` typed and added already (for checking screens: TAPOCTRL_PAGE=add/<address>).
pub fn open_with(win: &Window, address: Option<&str>) {
    let body = widgets::column();
    let (page, _) = widgets::page(t("Add a device"), &widgets::scroll(&body));
    let top = gtk::Box::new(gtk::Orientation::Vertical, 12);
    top.set_margin_start(20);
    top.set_margin_end(20);
    top.set_margin_top(10);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let ip = adw::EntryRow::builder().title(t("Device address (IP)")).input_purpose(gtk::InputPurpose::Number).build();
    crate::ui::hint::fits(&ip);
    list.append(&ip);
    top.append(&list);
    let add_btn = widgets::cta(t("Add"), Some("list-add-symbolic"), |_| {});
    add_btn.set_sensitive(false);
    top.append(&add_btn);
    let not_local = widgets::text(t("That isn't an address on your home network. TapoCtrl only connects to private addresses such as 192.168.x.x or 10.x.x.x."), &["error-text", "caption"]);
    not_local.set_visible(false);
    top.append(&not_local);
    let message = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    message.add_css_class("banner");
    message.add_css_class("info");
    message.set_margin_start(0);
    message.set_margin_end(0);
    message.append(&gtk::Image::from_icon_name("network-offline-symbolic"));
    let message_text = widgets::text("", &[]);
    message_text.set_hexpand(true);
    message.append(&message_text);
    message.set_visible(false);
    top.append(&message);
    top.append(&widgets::text(t("You'll find the address in your router's list of connected devices. Giving the device a fixed address there keeps it the same. Adding by address also works through a VPN such as Tailscale when it has a route to your home network."), &["dim-label", "caption"]));
    body.append(&top);
    let scan_group = Group::new(Some(t("Scan network"))).with_footer(t("Scan network asks every address on this phone's Wi-Fi subnet whether it's a Tapo device, also while a VPN such as Tailscale is on, and sends TP-Link's local discovery packet (as a broadcast and to each address). A network range is asked address by address the same way. Scanning only reads: nothing about your account is sent and no device is changed."));
    body.append(&scan_group.root);
    let s = Rc::new(Screen {
        win: win.clone(),
        page: page.clone(),
        message,
        message_text,
        adding: Cell::new(false),
        scanning: Cell::new(false),
        scanned: Cell::new(false),
        scan_id: Cell::new(0),
        stop: RefCell::new(None),
        progress: Cell::new((0, 0)),
        found: RefCell::new(vec![]),
        scan_group,
    });
    render_scan(&s);
    {
        let (s2, add_btn, not_local) = (s.clone(), add_btn.clone(), not_local.clone());
        ip.connect_changed(move |e| {
            let filtered: String = e.text().chars().filter(|c| c.is_ascii_digit() || *c == '.').take(15).collect();
            if filtered != e.text().as_str() {
                e.set_text(&filtered);
                return;
            }
            show_message(&s2, None);
            let ok = lan::parse(&filtered).is_some();
            add_btn.set_sensitive(ok);
            not_local.set_visible(!ok && filtered.matches('.').count() == 3 && !filtered.ends_with('.'));
        });
    }
    {
        let (s2, ip2) = (s.clone(), ip.clone());
        add_btn.connect_clicked(move |_| add(&s2, ip2.text().to_string(), None));
        let s3 = s.clone();
        ip.connect_entry_activated(move |e| {
            if lan::parse(&e.text()).is_some() {
                add(&s3, e.text().to_string(), None);
            }
        });
    }
    // Leaving the page stops a scan that's still running.
    let s2 = s.clone();
    page.connect_hidden(move |_| {
        if s2.scanning.get() {
            stop_scan(&s2);
        }
    });
    win.push(&page);
    if let Some(a) = address {
        ip.set_text(a);
        add(&s, a.to_string(), None);
    }
}
