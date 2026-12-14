// SPDX-License-Identifier: GPL-3.0-only
//! TapoCtrl for Linux phones: your TP-Link Tapo plugs, bulbs and cameras on your home network, without
//! the Tapo app and without TP-Link's cloud, on GTK4/libadwaita.

mod data;
mod i18n;
mod net;
mod rt;
mod tapo;
mod theme;
mod ui;

use adw::prelude::*;
use gtk::gio;

pub const APP_ID: &str = "com.vknxworks.TapoCtrl";

/// The app id in use: TAPOCTRL_TEST=1 gives a test instance its own (com.vknxworks.TapoCtrl.Test), so it
/// never talks to a running TapoCtrl and keeps its own keyring items.
pub fn app_id() -> &'static str {
    if std::env::var_os("TAPOCTRL_TEST").is_some_and(|v| v == "1") { "com.vknxworks.TapoCtrl.Test" } else { APP_ID }
}

/// Debug output with TAPOCTRL_DEBUG set (never anything secret).
pub fn debug(msg: &str) {
    if std::env::var_os("TAPOCTRL_DEBUG").is_some() {
        eprintln!("tapoctrl: {msg}");
    }
}

fn main() -> gtk::glib::ExitCode {
    let _ = rt::rt();
    gio::resources_register_include!("tapoctrl.gresource").expect("bundled resources");
    let app = adw::Application::builder().application_id(app_id()).build();
    app.connect_startup(|app| {
        let p = data::prefs::load();
        theme::init("/com/vknxworks/TapoCtrl", p.theme_key(), p.wallpaper_colour, p.reduce_transparency);
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display).add_resource_path("/com/vknxworks/TapoCtrl/icons");
        }
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
        app.set_accels_for_action("app.quit", &["<Control>q"]);
        data::devices::start();
    });
    app.connect_activate(activate);
    app.run()
}

fn activate(app: &adw::Application) {
    if let Some(w) = ui::window::Window::current() {
        w.present();
        return;
    }
    let win = ui::window::Window::new(app);
    win.start();
    win.present();
}
