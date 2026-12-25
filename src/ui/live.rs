// SPDX-License-Identifier: GPL-3.0-only
//! A camera's live picture on its page (CameraLive.kt). The picture comes from the camera's own
//! stream port ([crate::tapo::stream]), is decrypted here and fed straight into a GStreamer player
//! (appsrc → playbin: demuxer, parser, decoder → gtk4paintablesink, as FrigateCtrl's live view):
//! nothing is written to storage or offered on any address, and the phone asks nobody but the camera.
//! The sound is left out. The phone's hardware decoder is used when it works; a picture that
//! doesn't come or freezes while the camera keeps sending is started again once in software.
//!
//! It plays only while the camera's page is on screen and TapoCtrl is in front: leaving the page,
//! switching to another app or the phone's screen going off closes the connection, so the camera
//! isn't kept streaming (and the phone's battery isn't used) for nobody. While a picture shows,
//! the screen is kept on. With privacy mode on, nothing is connected: the page says so instead.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use adw::prelude::*;
use gst::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::tapo::stream::{Problem, Quality, Stream};
use crate::ui::window::Window;

/// No picture this long after the camera started sending: the player can't show it.
const NO_PICTURE_S: i64 = 10;
/// A picture that hasn't changed for this long while the camera keeps sending has frozen.
const FROZEN_S: i64 = 6;
/// Video waiting for the player beyond this (it stopped reading): start again at the live edge.
const MAX_QUEUED: u64 = 8 * 1024 * 1024;

enum Event {
    /// Signed in and the first video arrived.
    Data,
    Failed(Problem),
    /// The stream stopped after it had started.
    Ended,
}

struct Running {
    stop: Arc<AtomicBool>,
    closer: Rc<RefCell<Option<std::net::TcpStream>>>,
    pipeline: RefCell<Option<gst::Element>>,
    bus_watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    /// A picture has been shown.
    rendered: Cell<bool>,
    /// Boot-clock seconds of the last new picture, of the last video from the camera, and of its first.
    last_frame: Cell<i64>,
    last_data: Cell<i64>,
    first_data: Cell<i64>,
}

impl Running {
    fn end(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(c) = self.closer.take() {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
        self.bus_watch.replace(None);
        // Not borrowed while it stops (stopping can call back into the player).
        let p = self.pipeline.borrow_mut().take();
        if let Some(p) = p {
            let _ = p.set_state(gst::State::Null);
        }
    }
}

fn now_s() -> i64 {
    glib::monotonic_time() / 1_000_000
}

/// Lets the player pick the phone's hardware (V4L2) video decoders, or keeps it away from them:
/// their rank, read when the next picture is plugged together (JellyCtrl's switch).
fn set_hw_decoding(on: bool) {
    static RANKS: std::sync::OnceLock<Vec<(gst::ElementFactory, gst::Rank)>> = std::sync::OnceLock::new();
    let ranks = RANKS.get_or_init(|| {
        gst::Registry::get()
            .features_by_plugin("video4linux2")
            .into_iter()
            .filter_map(|f| f.downcast::<gst::ElementFactory>().ok())
            .filter(|ef| ef.klass().contains("Decoder") && ef.klass().contains("Video"))
            .map(|ef| {
                let r = ef.rank();
                (ef, r)
            })
            .collect()
    });
    for (ef, rank) in ranks {
        ef.set_rank(if on { *rank } else { gst::Rank::NONE });
    }
}

/// What to do when the picture doesn't come or freezes although the camera sends: once more in
/// software when the hardware decoder was in use; otherwise say so and offer "Try again".
#[derive(Debug, PartialEq, Clone, Copy)]
enum Trouble {
    Fine,
    AgainInSoftware,
    GiveUp,
}

/// `rendered`: a picture was shown; `since_frame`/`since_data`/`since_first_data`: seconds since the
/// last new picture, the last video from the camera and its first (None: no video yet).
fn trouble(rendered: bool, since_frame: i64, since_data: Option<i64>, since_first_data: Option<i64>, software: bool) -> Trouble {
    let stuck = if rendered {
        // Frozen only while video keeps arriving; a camera that went quiet is the stream's own ending.
        since_frame >= FROZEN_S && since_data.is_some_and(|d| d < 3)
    } else {
        since_first_data.is_some_and(|d| d >= NO_PICTURE_S)
    };
    match (stuck, software) {
        (false, _) => Trouble::Fine,
        (true, false) => Trouble::AgainInSoftware,
        (true, true) => Trouble::GiveUp,
    }
}

/// The picture with what lies over it: the one on the page, and the one that fills the screen.
struct View {
    root: gtk::Overlay,
    picture: gtk::Picture,
    message: gtk::Label,
    spinner: adw::Spinner,
    retry: gtk::Button,
    quality_btn: gtk::Button,
    /// Full screen, or back out of it.
    full_btn: gtk::Button,
}

impl View {
    fn new(full: bool) -> View {
        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).build();
        picture.add_css_class("live-picture");
        let child: gtk::Widget = if full {
            zoomable(&picture).upcast()
        } else {
            // 16:9 at a phone's width; the picture is fitted inside whatever the frame gets.
            let frame = gtk::AspectFrame::builder().ratio(16.0 / 9.0).obey_child(false).child(&picture).height_request(208).hexpand(true).build();
            frame.add_css_class("live-frame");
            frame.set_overflow(gtk::Overflow::Hidden);
            frame.upcast()
        };
        let root = gtk::Overlay::builder().child(&child).build();
        root.add_css_class("live");
        let message = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).max_width_chars(30).css_classes(["live-message"]).build();
        let spinner = adw::Spinner::builder().width_request(28).height_request(28).halign(gtk::Align::Center).build();
        let retry = gtk::Button::builder().label(t("Try again")).halign(gtk::Align::Center).css_classes(["pill", "live-retry"]).build();
        let centre = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).halign(gtk::Align::Center).valign(gtk::Align::Center).margin_start(16).margin_end(16).build();
        centre.append(&spinner);
        centre.append(&message);
        centre.append(&retry);
        root.add_overlay(&centre);
        let quality_btn = gtk::Button::builder().label("HD").tooltip_text(t("Picture quality")).css_classes(["live-quality"]).build();
        let (icon, tip) = if full { ("view-restore-symbolic", t("Leave full screen")) } else { ("view-fullscreen-symbolic", t("Full screen")) };
        let full_btn = gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["circular", "live-full"]).visible(full).build();
        let buttons = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(8).halign(gtk::Align::End).valign(gtk::Align::End).margin_bottom(8).margin_end(8).build();
        buttons.append(&quality_btn);
        buttons.append(&full_btn);
        root.add_overlay(&buttons);
        View { root, picture, message, spinner, retry, quality_btn, full_btn }
    }
}

/// How far the picture can be pinched up.
const MAX_ZOOM: f64 = 5.0;

/// The picture filling the screen: pinch to zoom in, drag to look around.
fn zoomable(picture: &gtk::Picture) -> gtk::ScrolledWindow {
    picture.set_hexpand(true);
    picture.set_vexpand(true);
    let sw = gtk::ScrolledWindow::builder().child(picture).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::External).kinetic_scrolling(false).css_classes(["live-full-page"]).build();
    let zoom = gtk::GestureZoom::new();
    zoom.set_propagation_phase(gtk::PropagationPhase::Capture);
    // The zoom now, and when the fingers came down.
    let (now, from) = (Rc::new(Cell::new(1.0f64)), Rc::new(Cell::new(1.0f64)));
    let (n2, f2) = (now.clone(), from.clone());
    zoom.connect_begin(move |g, _| {
        f2.set(n2.get());
        g.set_state(gtk::EventSequenceState::Claimed);
    });
    let (weak, pic) = (sw.downgrade(), picture.downgrade());
    zoom.connect_scale_changed(move |g, by| {
        let (Some(sw), Some(pic)) = (weak.upgrade(), pic.upgrade()) else { return };
        let (old, new) = (now.get(), (from.get() * by).clamp(1.0, MAX_ZOOM));
        if old == new {
            return;
        }
        now.set(new);
        let (w, h) = (sw.width() as f64, sw.height() as f64);
        if new == 1.0 {
            pic.set_size_request(-1, -1);
        } else {
            pic.set_size_request((w * new) as i32, (h * new) as i32);
        }
        // What is between the fingers stays there.
        let (cx, cy) = g.bounding_box_center().unwrap_or((w / 2.0, h / 2.0));
        for (adj, c, size) in [(sw.hadjustment(), cx, w), (sw.vadjustment(), cy, h)] {
            let to = (adj.value() + c) * new / old - c;
            adj.set_upper(size * new);
            adj.set_value(to);
        }
    });
    sw.add_controller(zoom);
    sw
}

pub struct Live {
    pub root: gtk::Overlay,
    win: Window,
    ip: String,
    view: View,
    /// The view that fills the screen, while it is open.
    full: RefCell<Option<Rc<View>>>,
    /// What the player shows now.
    paintable: RefCell<Option<gtk::gdk::Paintable>>,
    /// The message, busy, and "Try again", as shown now.
    shown: RefCell<(Option<String>, bool, bool)>,
    quality: Cell<Quality>,
    /// Privacy mode as last reported by the camera (None: not known yet).
    privacy: Cell<Option<bool>>,
    /// The page is on screen and the app in front.
    wanted: Cell<bool>,
    running: RefCell<Option<Rc<Running>>>,
    inhibit: Cell<Option<u32>>,
    /// The picture stopped or couldn't start: wait for a tap on "Try again" instead of reconnecting
    /// by itself over and over.
    halted: Cell<bool>,
    /// The hardware decoder let this page down: software for the rest of its life.
    software: Cell<bool>,
}

/// The stream port of a camera; the stand-in cameras of a test run sit on 127.0.0.1:(18800 + N) for
/// the simulated address 127.0.0.N.
fn stream_addr(ip: &str) -> Option<SocketAddr> {
    let a: Ipv4Addr = crate::net::lan::parse(ip)?;
    if a.is_loopback() && crate::net::lan::test_loopback() {
        return Some(SocketAddr::from(([127, 0, 0, 1], 18800 + a.octets()[3] as u16)));
    }
    Some(SocketAddr::from((a, crate::tapo::stream::PORT)))
}

fn problem_text(p: Problem) -> &'static str {
    match p {
        Problem::Unreachable => t("The camera's video can't be reached. Is it on, and on this network?"),
        Problem::WrongAccount => t("The camera refused this Tapo account for video. If you changed the account's password, update it under Tapo account."),
        Problem::NotUnderstood => t("This camera's video isn't supported by TapoCtrl."),
        Problem::Ended => t("The picture stopped."),
        Problem::NotPlayable => t("This phone can't play the camera's video."),
    }
}

impl Live {
    pub fn new(win: &Window, ip: &str) -> Rc<Live> {
        let view = View::new(false);
        let root = view.root.clone();
        root.set_margin_start(16);
        root.set_margin_end(16);
        root.set_margin_top(8);
        let me = Rc::new(Live {
            root,
            win: win.clone(),
            ip: ip.to_string(),
            view,
            full: RefCell::new(None),
            paintable: RefCell::new(None),
            shown: RefCell::new((None, false, false)),
            quality: Cell::new(Quality::Hd),
            privacy: Cell::new(None),
            wanted: Cell::new(false),
            running: RefCell::new(None),
            inhibit: Cell::new(None),
            halted: Cell::new(false),
            // Test builds: TAPOCTRL_TEST_SOFTWARE=1 starts without the hardware decoder.
            software: Cell::new(crate::test_env("TAPOCTRL_TEST_SOFTWARE").is_ok()),
        });
        me.show_state(None, false, false);
        me.connect(&me.view);
        let w = Rc::downgrade(&me);
        me.view.full_btn.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.open_full();
            }
        });
        // A tap on the picture does the same.
        let tap = gtk::GestureClick::new();
        let w = Rc::downgrade(&me);
        tap.connect_released(move |_, _, _, _| {
            if let Some(me) = w.upgrade().filter(|me| me.view.full_btn.is_visible()) {
                me.open_full();
            }
        });
        me.view.picture.add_controller(tap);
        // Only while it can be seen: on the page (mapped) with TapoCtrl in front.
        let w = Rc::downgrade(&me);
        let look = move || {
            if let Some(me) = w.upgrade() {
                me.look();
            }
        };
        let l = look.clone();
        me.root.connect_map(move |_| l());
        // (A moment later: while this signal runs, the page still counts as mapped.)
        let l = look.clone();
        me.root.connect_unmap(move |_| {
            let l = l.clone();
            glib::idle_add_local_once(l);
        });
        let l = look.clone();
        let handler = win.widget().connect_is_active_notify(move |_| l());
        let (ww, handler) = (win.widget().downgrade(), RefCell::new(Some(handler)));
        let w = Rc::downgrade(&me);
        me.root.connect_destroy(move |_| {
            if let (Some(win), Some(h)) = (ww.upgrade(), handler.take()) {
                win.disconnect(h);
            }
            if let Some(me) = w.upgrade() {
                me.stop();
            }
        });
        me
    }

    /// What the camera says about privacy mode (from the page's refresh).
    pub fn set_privacy(self: &Rc<Self>, on: Option<bool>) {
        if self.privacy.get() != on {
            self.privacy.set(on);
            if on == Some(false) {
                self.halted.set(false);
            }
            self.sync();
        }
    }

    /// Plays only while one of its views is on screen with TapoCtrl in front.
    fn look(self: &Rc<Self>) {
        let on_screen = self.root.is_mapped() || self.full.borrow().as_ref().is_some_and(|v| v.root.is_mapped());
        self.wanted.set(on_screen && self.win.widget().is_active());
        self.sync();
    }

    /// The buttons both views have.
    fn connect(self: &Rc<Self>, v: &View) {
        let w = Rc::downgrade(self);
        v.retry.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.halted.set(false);
                me.sync();
            }
        });
        let w = Rc::downgrade(self);
        v.quality_btn.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.quality.set(if me.quality.get() == Quality::Hd { Quality::Sd } else { Quality::Hd });
                me.stop();
                me.halted.set(false);
                me.sync();
                me.show();
            }
        });
    }

    /// The picture over the whole screen (it follows how the phone is held); back returns to the page.
    fn open_full(self: &Rc<Self>) {
        if self.full.borrow().is_some() {
            return;
        }
        let v = Rc::new(View::new(true));
        self.connect(&v);
        let page = adw::NavigationPage::builder().title(t("Live picture")).child(&v.root).build();
        let w = self.win.clone();
        v.full_btn.connect_clicked(move |_| w.pop());
        self.full.replace(Some(v.clone()));
        self.show();
        let w = Rc::downgrade(self);
        v.root.connect_map(move |_| {
            if let Some(me) = w.upgrade() {
                me.win.widget().fullscreen();
                me.look();
            }
        });
        let w = Rc::downgrade(self);
        v.root.connect_unmap(move |_| {
            if let Some(me) = w.upgrade() {
                me.win.widget().unfullscreen();
                glib::idle_add_local_once(move || me.look());
            }
        });
        let w = Rc::downgrade(self);
        page.connect_hidden(move |_| {
            if let Some(me) = w.upgrade() {
                me.full.take();
                me.look();
            }
        });
        self.win.push(&page);
    }

    fn show_state(&self, text: Option<&str>, busy: bool, can_retry: bool) {
        self.shown.replace((text.map(str::to_string), busy, can_retry));
        self.show();
    }

    /// Both views show what is going on.
    fn show(&self) {
        let full = self.full.borrow().clone();
        let paintable = self.paintable.borrow().clone();
        let (text, busy, can_retry) = self.shown.borrow().clone();
        for v in std::iter::once(&self.view).chain(full.as_deref()) {
            v.message.set_label(text.as_deref().unwrap_or(""));
            v.message.set_visible(text.is_some());
            v.spinner.set_visible(busy);
            v.retry.set_visible(can_retry);
            v.quality_btn.set_visible(self.privacy.get() == Some(false));
            v.quality_btn.set_label(if self.quality.get() == Quality::Hd { "HD" } else { "SD" });
            v.picture.set_paintable(paintable.as_ref());
        }
        // Not from the question after adding a camera: the page would open behind it.
        let playing = paintable.is_some() && text.is_none() && !busy;
        self.view.full_btn.set_visible(playing && self.root.ancestor(adw::Dialog::static_type()).is_none());
    }

    fn keep_screen_on(&self, on: bool) {
        let Some(app) = self.win.widget().application() else { return };
        match (on, self.inhibit.get()) {
            (true, None) => self.inhibit.set(Some(app.inhibit(Some(self.win.widget()), gtk::ApplicationInhibitFlags::IDLE, Some(t("Live picture"))))),
            (false, Some(c)) => {
                app.uninhibit(c);
                self.inhibit.set(None);
            }
            _ => {}
        }
    }

    fn stop(&self) {
        if let Some(r) = self.running.take() {
            r.end();
        }
        self.paintable.replace(None);
        self.show();
        self.keep_screen_on(false);
    }

    /// Starts or stops for what is wanted now.
    fn sync(self: &Rc<Self>) {
        self.show();
        if self.privacy.get() == Some(true) {
            self.stop();
            self.show_state(Some(t("Privacy mode is on: the lens is covered, so there is no picture.")), false, false);
            return;
        }
        if !self.wanted.get() || self.privacy.get().is_none() {
            let was = self.running.borrow().is_some();
            self.stop();
            if was || self.privacy.get().is_none() {
                self.show_state(None, self.privacy.get().is_none(), false);
            }
            return;
        }
        if self.running.borrow().is_some() || self.halted.get() {
            return;
        }
        self.start();
    }

    fn start(self: &Rc<Self>) {
        let Some(addr) = stream_addr(&self.ip) else {
            self.show_state(Some(problem_text(Problem::Unreachable)), false, false);
            return;
        };
        self.show_state(Some(t("Connecting to the camera…")), true, false);
        let run = Rc::new(Running {
            stop: Arc::new(AtomicBool::new(false)),
            closer: Rc::new(RefCell::new(None)),
            pipeline: RefCell::new(None),
            bus_watch: RefCell::new(None),
            rendered: Cell::new(false),
            last_frame: Cell::new(0),
            last_data: Cell::new(0),
            first_data: Cell::new(0),
        });
        self.running.replace(Some(run.clone()));
        // The player: the camera's stream (an MPEG transport stream) goes in as bytes; playbin finds
        // the demuxer, parser and decoder; the picture comes out as a paintable for the page.
        let _ = gst::init();
        set_hw_decoding(!self.software.get());
        let made = gst::ElementFactory::make("playbin").build().ok().zip(gst::ElementFactory::make("gtk4paintablesink").build().ok());
        let Some((playbin, sink)) = made else {
            self.stop();
            self.halted.set(true);
            self.show_state(Some(t("This phone can't play the camera's video.")), false, true);
            return;
        };
        // A live picture: each frame is shown when it arrives, not held to the stream's own clock (a
        // camera's clock and the network never run exactly like the phone's: held to it, frames that
        // come a little late would be thrown away and the picture would stutter or stand still).
        sink.set_property("sync", false);
        let paintable = sink.property::<gtk::gdk::Paintable>("paintable");
        let (weak, r2) = (Rc::downgrade(self), Rc::downgrade(&run));
        paintable.connect_invalidate_contents(move |_| {
            let (Some(me), Some(run)) = (weak.upgrade(), r2.upgrade()) else { return };
            run.last_frame.set(now_s());
            if !run.rendered.replace(true) && me.running.borrow().as_ref().is_some_and(|r| Rc::ptr_eq(r, &run)) {
                me.show_state(None, false, false);
                me.keep_screen_on(true);
                // Test builds: which decoder shows the picture.
                #[cfg(feature = "testhooks")]
                if let Some(bin) = run.pipeline.borrow().as_ref().and_then(|p| p.clone().downcast::<gst::Bin>().ok()) {
                    let names: Vec<String> = bin.iterate_recurse().into_iter().flatten().filter(|e| e.factory().is_some_and(|f| f.klass().contains("Decoder") && f.klass().contains("Video"))).map(|e| e.factory().map(|f| f.name().to_string()).unwrap_or_default()).collect();
                    eprintln!("TEST live: first picture, decoder {names:?}");
                }
            }
        });
        self.paintable.replace(Some(paintable.clone()));
        self.show();
        playbin.set_property("video-sink", &sink);
        playbin.set_property("uri", "appsrc://");
        // Video only (no sound, no subtitles).
        playbin.set_property_from_str("flags", "video");
        let src: Arc<Mutex<Option<gst_app::AppSrc>>> = Arc::new(Mutex::new(None));
        let s2 = src.clone();
        playbin.connect("source-setup", false, move |v| {
            if let Some(a) = v.get(1).and_then(|x| x.get::<gst::Element>().ok()).and_then(|el| el.downcast::<gst_app::AppSrc>().ok()) {
                a.set_property("is-live", false);
                a.set_stream_type(gst_app::AppStreamType::Stream);
                a.set_format(gst::Format::Bytes);
                a.set_max_bytes(MAX_QUEUED * 2);
                a.set_property("block", false);
                *s2.lock().unwrap() = Some(a);
            }
            None
        });
        let (tx, rx) = async_channel::unbounded::<Event>();
        if let Some(bus) = playbin.bus() {
            let tx = tx.clone();
            let r2 = Rc::downgrade(&run);
            let watch = bus.add_watch_local(move |_, msg| {
                let Some(run) = r2.upgrade() else { return glib::ControlFlow::Break };
                match msg.view() {
                    gst::MessageView::Error(e) => {
                        #[cfg(feature = "testhooks")]
                        eprintln!("TEST live: player error: {} ({:?})", e.error(), e.debug());
                        let _ = e;
                        let _ = tx.try_send(if run.rendered.get() { Event::Ended } else { Event::Failed(Problem::NotPlayable) });
                    }
                    gst::MessageView::Eos(_) => {
                        let _ = tx.try_send(if run.rendered.get() { Event::Ended } else { Event::Failed(Problem::Ended) });
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            });
            run.bus_watch.replace(watch.ok());
        }
        let _ = playbin.set_state(gst::State::Playing);
        run.pipeline.replace(Some(playbin));

        // The camera's side, on its own thread: sign in, then decrypted video into the player.
        let (ctx, crx) = async_channel::bounded::<std::net::TcpStream>(1);
        let (stop, quality) = (run.stop.clone(), self.quality.get());
        std::thread::spawn(move || {
            let Some(secret) = crate::data::account::parts().camera else {
                let _ = tx.send_blocking(Event::Failed(Problem::WrongAccount));
                return;
            };
            let mut stream = match Stream::open(addr, &secret, quality) {
                Ok(s) => s,
                Err(p) => {
                    let _ = tx.send_blocking(Event::Failed(p));
                    return;
                }
            };
            if let Some(c) = stream.closer() {
                let _ = ctx.send_blocking(c);
            }
            // The player's source is there as soon as it starts; give it a moment.
            let mut app = None;
            for _ in 0..200 {
                app = src.lock().unwrap().clone();
                if app.is_some() || stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            let mut started = false;
            if let Some(app) = app {
                let mut buf = vec![0u8; 188 * 64];
                while !stop.load(Ordering::SeqCst) {
                    match stream.read(&mut buf) {
                        Ok(n) if n > 0 => {
                            started = true;
                            // The player stopped reading: don't pile up video in memory.
                            if app.current_level_bytes() > MAX_QUEUED || app.push_buffer(gst::Buffer::from_slice(buf[..n].to_vec())).is_err() {
                                break;
                            }
                            let _ = tx.try_send(Event::Data);
                        }
                        _ => break,
                    }
                }
                let _ = app.end_of_stream();
            }
            if !stop.load(Ordering::SeqCst) {
                let _ = tx.send_blocking(if started { Event::Ended } else { Event::Failed(Problem::Ended) });
            }
        });
        let closer = run.closer.clone();
        let r2 = Rc::downgrade(&run);
        glib::MainContext::default().spawn_local(async move {
            if let Ok(c) = crx.recv().await {
                // Stopped before the sign-in was through: close it now.
                if r2.upgrade().is_some_and(|r| !r.stop.load(Ordering::SeqCst)) {
                    closer.replace(Some(c));
                } else {
                    let _ = c.shutdown(std::net::Shutdown::Both);
                }
            }
        });
        // No picture although the camera sends, or a frozen one: once more in software, then say so.
        let (weak, r2) = (Rc::downgrade(self), Rc::downgrade(&run));
        glib::timeout_add_seconds_local(1, move || {
            let (Some(me), Some(run)) = (weak.upgrade(), r2.upgrade()) else { return glib::ControlFlow::Break };
            if !me.running.borrow().as_ref().is_some_and(|r| Rc::ptr_eq(r, &run)) {
                return glib::ControlFlow::Break;
            }
            let n = now_s();
            let since = |c: &Cell<i64>| (c.get() > 0).then(|| n - c.get());
            match trouble(run.rendered.get(), n - run.last_frame.get(), since(&run.last_data), since(&run.first_data), me.software.get()) {
                Trouble::Fine => glib::ControlFlow::Continue,
                Trouble::AgainInSoftware => {
                    #[cfg(feature = "testhooks")]
                    eprintln!("TEST live: no picture or frozen with the hardware decoder: again in software");
                    me.software.set(true);
                    me.stop();
                    me.sync();
                    glib::ControlFlow::Break
                }
                Trouble::GiveUp => {
                    me.stop();
                    me.halted.set(true);
                    me.show_state(Some(problem_text(Problem::NotPlayable)), false, true);
                    glib::ControlFlow::Break
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(ev) = rx.recv().await {
                let Some(me) = weak.upgrade() else { return };
                // An old connection's last words don't touch a newer one.
                if !me.running.borrow().as_ref().is_some_and(|r| Rc::ptr_eq(r, &run)) {
                    return;
                }
                match ev {
                    Event::Data => {
                        let n = now_s();
                        run.last_data.set(n);
                        if run.first_data.get() == 0 {
                            run.first_data.set(n);
                        }
                    }
                    Event::Failed(p) => {
                        me.stop();
                        me.halted.set(true);
                        me.show_state(Some(problem_text(p)), false, true);
                        return;
                    }
                    Event::Ended => {
                        me.stop();
                        me.halted.set(true);
                        me.show_state(Some(problem_text(Problem::Ended)), false, true);
                        return;
                    }
                }
            }
        });
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.end();
        }
        if let (Some(c), Some(app)) = (self.inhibit.take(), self.win.widget().application()) {
            app.uninhibit(c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_the_picture_is_in_trouble() {
        // Still connecting (no video yet): wait, however long the sign-in takes.
        assert_eq!(trouble(false, 100, None, None, false), Trouble::Fine);
        // Video arrives but no picture: fine for a while, then software, then give up.
        assert_eq!(trouble(false, 100, Some(0), Some(NO_PICTURE_S - 1), false), Trouble::Fine);
        assert_eq!(trouble(false, 100, Some(0), Some(NO_PICTURE_S), false), Trouble::AgainInSoftware);
        assert_eq!(trouble(false, 100, Some(0), Some(NO_PICTURE_S), true), Trouble::GiveUp);
        // A picture that moves.
        assert_eq!(trouble(true, 0, Some(0), Some(60), false), Trouble::Fine);
        assert_eq!(trouble(true, FROZEN_S - 1, Some(0), Some(60), false), Trouble::Fine);
        // Frozen while the camera keeps sending: the decoder.
        assert_eq!(trouble(true, FROZEN_S, Some(1), Some(60), false), Trouble::AgainInSoftware);
        assert_eq!(trouble(true, FROZEN_S, Some(1), Some(60), true), Trouble::GiveUp);
        // Nothing new because the camera went quiet: not the player's fault (the stream ends by itself).
        assert_eq!(trouble(true, 30, Some(30), Some(60), false), Trouble::Fine);
    }
}
