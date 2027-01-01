// SPDX-License-Identifier: GPL-3.0-only
#[allow(dead_code)] // shared, identical in every Ctrl app; here only for the glow's radius (Android's tab bar doesn't blur)
pub mod calm;
pub mod room;
pub mod title_slot;
pub mod slider;
pub mod inview;
pub mod unreadable;
pub mod fit;
pub mod blurbar;
pub mod flat;
pub mod glow;
pub mod account;
pub mod add;
pub mod camera;
pub mod climate;
pub mod device;
pub mod egg;
pub mod energy;
pub mod firmware;
pub mod home;
pub mod info;
pub mod live;
pub mod cover;
pub mod lock;
pub mod pull;
pub mod settings;
#[cfg(feature = "testhooks")]
pub mod frametest;
pub mod release;
#[cfg(feature = "testhooks")]
pub mod soak;
pub mod util;
pub mod hint;
pub mod touchtext;
pub mod widgets;
pub mod window;
pub mod you;

use window::Window;

/// Opens a screen by name (TAPOCTRL_PAGE, for checking screens on a device): "add", "add/<address>", "account", "you",
/// "settings", "app-lock", "egg", and "device/<n>", "camera/<n>", "energy/<n>", "info/<n>",
/// "firmware/<n>" with the device's place in the list (0 = first) or its id.
pub fn open_target(win: &Window, target: &str) {
    if crate::data::lock::enabled() && !crate::data::lock::is_open() {
        lock::open_after_unlock(target);
        return;
    }
    let parts: Vec<&str> = target.split('/').collect();
    let id = parts.get(1).and_then(|x| {
        let list = crate::data::devices::devices();
        x.parse::<usize>().ok().and_then(|i| list.get(i).map(|d| d.id.clone())).or_else(|| list.iter().find(|d| d.id == *x).map(|d| d.id.clone()))
    });
    match (parts[0], id) {
        ("add", _) if parts.len() == 2 => add::open_with(win, Some(parts[1])),
        ("add", _) => add::open(win),
        ("account", _) => account::open(win),
        ("you", _) => you::open(win),
        ("toast", _) => win.toast("A message that is long enough to wrap over two lines"),
        ("settings", _) => settings::open(win),
        ("app-lock", _) => lock::pin_request(win, lock::Request::Enable, || {}),
        ("egg", _) => egg::disco(),
        ("device", Some(id)) => device::open(win, &id),
        ("camera", Some(id)) => camera::open(win, &id),
        ("energy", Some(id)) => energy::open(win, &id),
        ("info", Some(id)) => info::open(win, &id),
        ("firmware", Some(id)) => firmware::open(win, &id),
        _ => {}
    }
}
