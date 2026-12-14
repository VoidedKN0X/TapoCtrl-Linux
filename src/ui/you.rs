// SPDX-License-Identifier: GPL-3.0-only
//! You (YouScreen.kt), opened from the profile picture: TapoCtrl has no accounts, so the card at the top
//! is this phone; then Settings, and the About section every Ctrl app ends with.

use adw::prelude::*;

use crate::i18n::{f, t};
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

const SPONSOR_URL: &str = "https://github.com/sponsors/VoidedKN0X";
const REPO_URL: &str = "https://github.com/VoidedKN0X/TapoCtrl-Linux";
const ISSUES_URL: &str = "https://github.com/VoidedKN0X/TapoCtrl-Linux/issues";
const LICENCE_URL: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

/// The phone's name (its pretty host name), as Android shows the device name.
fn phone_name() -> String {
    let pretty = std::fs::read_to_string("/etc/machine-info").ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("PRETTY_HOSTNAME=").map(|v| v.trim_matches('"').to_string())));
    let model = std::fs::read_to_string("/proc/device-tree/model").ok().map(|s| s.trim_end_matches('\0').trim().to_string());
    pretty.or(model).filter(|s| !s.is_empty()).unwrap_or_else(|| t("This phone").to_string())
}

pub fn open(win: &Window) {
    let body = widgets::column();
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    head.set_margin_start(22);
    head.set_margin_end(22);
    head.set_margin_top(14);
    head.set_margin_bottom(18);
    let tile = gtk::Image::builder().icon_name("phone-symbolic").pixel_size(30).css_classes(["hero-tile"]).build();
    tile.set_size_request(68, 68);
    tile.set_valign(gtk::Align::Center);
    head.append(&tile);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_valign(gtk::Align::Center);
    texts.set_hexpand(true);
    texts.append(&gtk::Label::builder().label(phone_name()).xalign(0.0).wrap(true).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["title-2"]).build());
    texts.append(&gtk::Label::builder().label(t("Home network only · no cloud")).xalign(0.0).wrap(true).css_classes(["mono", "dim-label", "caption"]).build());
    head.append(&texts);
    body.append(&head);

    let g = Group::new(Some(t("App")));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Settings"), Some(t("Tapo account, energy tariff and privacy")), Some("emblem-system-symbolic"), move || crate::ui::settings::open(&w)));
    body.append(&g.root);

    let g = Group::new(Some(t("About")));
    for (title, sub, icon, url) in [
        (t("Report a bug"), t("Found a problem or have an idea? Open an issue on GitHub"), "dialog-warning-symbolic", ISSUES_URL),
        (t("Source code"), "github.com/VoidedKN0X/TapoCtrl-Linux", "text-x-generic-symbolic", REPO_URL),
    ] {
        let w = win.clone();
        g.add(&widgets::nav_row(title, Some(sub), Some(icon), move || widgets::open_url(&w, url)));
    }
    let w = win.clone();
    let lic = widgets::button_row(t("Licence"), Some(t("GNU General Public License v3.0")), Some("help-about-symbolic"), move || widgets::open_url(&w, LICENCE_URL));
    lic.add_suffix(&gtk::Label::builder().label("GPL-3.0").css_classes(["dim-label"]).build());
    g.add(&lic);
    body.append(&g.root);

    let foot = gtk::Box::new(gtk::Orientation::Vertical, 14);
    foot.set_margin_start(20);
    foot.set_margin_end(20);
    foot.set_margin_top(18);
    let w = win.clone();
    foot.append(&widgets::cta(t("Support TapoCtrl"), Some("starred-symbolic"), move |_| widgets::open_url(&w, SPONSOR_URL)));
    let center = |s: &str, css: &[&str]| {
        let l = widgets::text(s, css);
        l.set_xalign(0.5);
        l.set_justify(gtk::Justification::Center);
        l
    };
    foot.append(&center(&t("Google-free · Telemetry-free · arm64").to_uppercase(), &["lock-brand"]));
    foot.append(&center(&f("TapoCtrl {a0} · VKNXWorks", &[("a0", &env!("CARGO_PKG_VERSION"))]), &["mono", "dim-label", "caption"]));
    body.append(&foot);
    let (page, _) = widgets::page(t("Profile"), &widgets::scroll(&body));
    page.set_tag(Some("you"));
    win.push(&page);
}
