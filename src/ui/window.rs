// SPDX-License-Identifier: GPL-3.0-only
//! The one window (AppRoot.kt): no tabs, the device list is home and everything else opens on top of
//! it; toasts; the layer the easter egg plays on; and the app lock watching when you leave and return.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

#[derive(Clone)]
pub struct Window(Rc<Inner>);

struct Inner {
    win: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    overlay: gtk::Overlay,
}

thread_local! {
    static CURRENT: RefCell<Option<Window>> = const { RefCell::new(None) };
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&nav));
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&toasts));
        let win = adw::ApplicationWindow::builder().application(app).title("TapoCtrl").default_width(400).default_height(800).width_request(360).height_request(120).build();
        crate::ui::cover::install(&win, &overlay);
        crate::ui::touchtext::install(&win);
        crate::rt::watch_touch(&win);
        win.connect_is_active_notify(|w| {
            crate::debug(if w.is_active() { "window active" } else { "window inactive" });
            if w.is_active() {
                crate::ui::lock::on_foreground();
                // Back in the app: Home asks every device again (Android: on resume).
                if crate::data::lock::is_open() || !crate::data::lock::enabled() {
                    crate::ui::home::on_resume();
                }
            } else {
                crate::ui::lock::on_background();
            }
        });
        // Typing in a question goes on when the window gets lower or is turned (calm.rs).
        crate::ui::calm::dialogs(&win);
        crate::ui::inview::pages(&win);
        // Closed screens are freed (release.rs).
        crate::ui::release::watch(&win, &nav);
        // Test builds: TAPOCTRL_TEST_CLOSE=<secs> closes the window after that long (idle measurements).
        #[cfg(feature = "testhooks")]
        if let Some(secs) = std::env::var("TAPOCTRL_TEST_CLOSE").ok().and_then(|v| v.parse::<u32>().ok()) {
            let w = win.downgrade();
            gtk::glib::timeout_add_seconds_local_once(secs, move || {
                if let Some(w) = w.upgrade() {
                    gtk::prelude::GtkWindowExt::close(&w);
                }
            });
        }
        let this = Self(Rc::new(Inner { win, nav, toasts, overlay }));
        CURRENT.with(|c| c.replace(Some(this.clone())));
        this
    }

    pub fn current() -> Option<Window> {
        CURRENT.with(|c| c.borrow().clone())
    }
    pub fn present(&self) {
        // Locked before it's on the screen again, not once it is.
        crate::ui::lock::before_showing();
        self.0.win.present();
    }
    pub fn widget(&self) -> &adw::ApplicationWindow {
        &self.0.win
    }
    pub fn nav(&self) -> &adw::NavigationView {
        &self.0.nav
    }
    /// The layer over everything (the easter egg plays there).
    pub fn overlay(&self) -> &gtk::Overlay {
        &self.0.overlay
    }
    pub fn push(&self, p: &adw::NavigationPage) {
        self.0.nav.push(p);
        // A new screen never starts with a text field focused (that pops up the on-screen keyboard)
        // or a selectable text selected.
        let w = self.0.win.clone();
        gtk::glib::idle_add_local_once(move || {
            if w.visible_dialog().is_none() && GtkWindowExt::focus(&w).is_some_and(|f| f.is::<gtk::Text>() || f.is::<gtk::TextView>() || f.is::<gtk::Label>()) {
                GtkWindowExt::set_focus(&w, None::<&gtk::Widget>);
            }
        });
    }
    pub fn pop(&self) {
        self.0.nav.pop();
    }
    pub fn toast(&self, t: &str) {
        // A long text wraps instead of being cut off at the edge of the message.
        let toast = adw::Toast::new("");
        // Fewer characters a line when the text is large, or the message is measured wider than the
        // screen, too low for its lines, and the first and last line are cut off.
        let chars = (30.0 * 98304.0 / gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304) as f64) as i32;
        let label = gtk::Label::builder().label(t).wrap(t.chars().count() as i32 > chars).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(chars).justify(gtk::Justification::Center).build();
        toast.set_custom_title(Some(&label));
        toast.set_timeout(4);
        self.0.toasts.add_toast(toast);
    }

    /// Builds Home, and the lock screen over it when the app lock is on.
    pub fn start(&self) {
        self.0.nav.replace(&[crate::ui::home::page(self)]);
        if crate::data::lock::enabled() && !crate::data::lock::is_open() {
            crate::ui::lock::lock_screen(self);
        }
        // The list is read in the background; then it is known what couldn't be read.
        let w = self.clone();
        crate::rt::spawn_local(async move {
            while !crate::data::devices::loaded() {
                gtk::glib::timeout_future(std::time::Duration::from_millis(500)).await;
            }
            tell_unreadable(w.widget());
        });
        let me = self.clone();
        crate::saved::on_failure(move || {
            let now = me.widget().is_visible() && !(crate::data::lock::enabled() && !crate::data::lock::is_open());
            if now {
                me.toast(crate::i18n::t("This couldn't be saved. Is this phone's storage full?"));
            }
            now
        });
        crate::saved::later();
    }

    /// Pops `page` if it's on the stack.
    pub fn close_page(&self, page: &adw::NavigationPage) {
        if self.0.nav.visible_page().as_ref() == Some(page) {
            self.0.nav.pop();
        } else if let Some(prev) = self.0.nav.previous_page(page) {
            self.0.nav.pop_to_page(&prev);
        }
    }
}

/// Says once what of the app's own files couldn't be read.
pub fn tell_unreadable(win: &impl IsA<gtk::Widget>) {
    // Behind the app lock the note stays where it is: unlocking calls this again.
    if win.as_ref().downcast_ref::<adw::ApplicationWindow>().is_some_and(crate::ui::cover::shown) {
        return;
    }
    crate::ui::unreadable::tell(win, &[
        (crate::data::devices::path(), crate::i18n::t("Devices: some may be missing. Add them again.")),
        (crate::data::prefs::path(), crate::i18n::t("Settings: some are back to what they were at the start. Check them.")),
        (crate::data::lock::lost_file(), crate::i18n::t("App lock: what it saved was damaged, so the lock is off now. Set a PIN again, and sign in again where the app asks for it.")),
    ]);
}
