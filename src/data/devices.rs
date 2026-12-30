// SPDX-License-Identifier: GPL-3.0-only
//! The saved device list and everything asked of the devices (Devices.kt, DeviceRepository).
//!
//! The list is one JSON text in ~/.local/share/tapoctrl/devices.json, encrypted at rest with the data
//! key from the keyring ("TAPOCTRL-REST1:" + Base64 of AES-256-GCM). Without a data key it is read and
//! written as ordinary text. A sealed list that can't be opened is never overwritten: Home says so and
//! offers to try again or to start empty (the old text is then kept aside, not deleted).
//!
//! Lives on the GTK main thread; device calls run on Tokio's blocking pool. Starting, refreshing,
//! scanning and adding only read (crate::tapo::reads); every change comes from a tap on that device's
//! own control.

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::data::{account, keys, prefs};
use crate::i18n::t;
use crate::net::{http, lan};
use crate::rt;
use crate::tapo::camera::{self, CameraClient, CameraStatus};
use crate::tapo::discovery::Found;
use crate::tapo::energy::{self, Series};
use crate::tapo::klap::{self, KlapClient};
use crate::tapo::model::{self, *};
use crate::tapo::passthrough::{SmartClient, saved_protocol};
use crate::tapo::{Caller, TResult, TapoError, crypto, methods, now_ms, reads};

pub const CAMERA_TYPE: &str = "SMART.IPCAMERA";
const PREFIX: &str = "TAPOCTRL-REST1:";

/// A device you added. Only what's needed to find it again and show it before it answers.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SavedDevice {
    pub id: String,
    pub ip: String,
    pub name: String,
    pub model: String,
    #[serde(rename = "type")]
    pub kind_type: String,
    pub mac: String,
    /// The room you put it in, or empty. The list's order is your own order.
    pub room: String,
    /// Cameras: the SHA-256 fingerprint of the camera's own certificate, as you confirmed it.
    pub cert_sha256: String,
    /// Older firmware: the login version it announced in a scan (2: hashes only); 0 when unknown.
    pub login_version: i64,
    /// Plugs and bulbs: "klap", "passthrough" or empty. A device saved as KLAP is never downgraded.
    pub protocol: String,
}

impl SavedDevice {
    pub fn is_camera(&self) -> bool {
        self.kind_type.to_uppercase().contains("CAMERA")
    }
    /// The device's name: its own nickname, else the model, else its address.
    pub fn label(&self, s: Option<&DeviceState>) -> String {
        s.and_then(|s| s.info.as_ref().map(|i| i.nickname.clone()).filter(|n| !n.trim().is_empty()))
            .or_else(|| s.and_then(|s| s.camera.as_ref().map(|c| c.name.clone()).filter(|n| !n.trim().is_empty())))
            .or_else(|| Some(self.name.clone()).filter(|n| !n.trim().is_empty()))
            .or_else(|| Some(self.model.clone()).filter(|n| !n.trim().is_empty()))
            .unwrap_or_else(|| self.ip.clone())
    }
    pub fn kind(&self, s: Option<&DeviceState>) -> DeviceKind {
        if self.is_camera() {
            return DeviceKind::Camera;
        }
        if let Some(i) = s.and_then(|s| s.info.as_ref()) {
            return i.kind();
        }
        let t = self.kind_type.to_uppercase();
        let m = self.model.to_uppercase();
        if t.contains("PLUG") {
            DeviceKind::Plug
        } else if t.contains("HUB") {
            DeviceKind::Hub
        } else if t.contains("SWITCH") {
            if m.contains('D') && m.starts_with("S5") { DeviceKind::Dimmer } else { DeviceKind::Switch }
        } else if t.contains("BULB") && m.starts_with("L9") {
            DeviceKind::Strip
        } else if t.contains("BULB") {
            DeviceKind::Bulb
        } else {
            DeviceKind::Other
        }
    }
}

/// What TapoCtrl currently knows about a device.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DeviceState {
    pub info: Option<DeviceInfo>,
    pub error: Option<TapoError>,
    pub busy: bool,
    pub energy: Option<EnergyUsage>,
    /// None: not asked yet; false: the device doesn't measure energy.
    pub energy_supported: Option<bool>,
    pub updated_at: i64,
    /// Feature ids from component_nego; None until asked.
    pub components: Option<Vec<String>>,
    pub children: Option<Vec<ChildInfo>>,
    pub led: Option<LedInfo>,
    pub auto_off: Option<AutoOffConfig>,
    pub usage: Option<DeviceUsage>,
    pub presets: Option<Vec<LightPreset>>,
    pub bulb_effects: Option<Vec<BulbEffect>>,
    pub camera: Option<CameraStatus>,
    /// The device has older firmware and is reached with securePassthrough.
    pub legacy_protocol: bool,
}

impl DeviceState {
    pub fn has(&self, component: &str) -> bool {
        self.components.as_ref().is_some_and(|c| c.iter().any(|x| x == component))
    }
}

pub enum AddResult {
    Added(#[allow(dead_code)] SavedDevice),
    AlreadyAdded,
    NotLocal,
    NoAnswer,
    /// The scan said there's a camera, but nothing answered on HTTPS there.
    CameraNoAnswer(String),
    /// A camera: its certificate's fingerprint, to confirm before anything is sent to it.
    ConfirmCertificate { ip: String, fingerprint: String, hint: Option<Found> },
}

// ---------------------------------------------------------------- the store

#[derive(Default)]
struct Store {
    devices: Vec<SavedDevice>,
    loaded: bool,
    /// Not loaded yet, as the keyring hasn't answered.
    waiting: bool,
    /// It was asked and didn't (its password question, if any, is gone).
    silent: bool,
    unreadable: bool,
    states: HashMap<String, DeviceState>,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
    static WATCHERS: RefCell<Vec<(gtk::glib::WeakRef<gtk::Widget>, std::rc::Weak<dyn Fn()>)>> = const { RefCell::new(Vec::new()) };
}

/// The saved list as worker threads see it (for the clients' look-ups).
static SNAPSHOT: Mutex<Vec<SavedDevice>> = Mutex::new(Vec::new());
static CLIENTS: Mutex<Option<HashMap<String, Arc<SmartClient>>>> = Mutex::new(None);
static CAMERAS: Mutex<Option<HashMap<String, Arc<CameraClient>>>> = Mutex::new(None);

pub fn path() -> std::path::PathBuf {
    prefs::data_dir().join("devices.json")
}

fn notify() {
    let list: Vec<Rc<dyn Fn()>> = WATCHERS.with(|w| {
        let mut w = w.borrow_mut();
        w.retain(|(r, f)| r.upgrade().is_some() && f.strong_count() > 0);
        w.iter().filter_map(|(_, f)| f.upgrade()).collect()
    });
    for f in list {
        f();
    }
}

/// Calls `f` after every change of the list or of a device's state, while `owner` lives.
pub fn watch(owner: &impl gtk::prelude::IsA<gtk::Widget>, f: impl Fn() + 'static) {
    use gtk::prelude::*;
    let w = owner.upcast_ref::<gtk::Widget>().downgrade();
    WATCHERS.with(|v| v.borrow_mut().push((w, crate::ui::release::tie(owner, std::rc::Rc::new(f) as std::rc::Rc<dyn Fn()>))));
}

pub fn devices() -> Vec<SavedDevice> {
    STORE.with(|s| s.borrow().devices.clone())
}

pub fn device(id: &str) -> Option<SavedDevice> {
    STORE.with(|s| s.borrow().devices.iter().find(|d| d.id == id).cloned())
}

pub fn loaded() -> bool {
    STORE.with(|s| s.borrow().loaded)
}

/// The list isn't there yet because the keyring takes its time (it may be asking for its password).
pub fn waiting() -> bool {
    STORE.with(|s| s.borrow().waiting && !s.borrow().loaded)
}

/// [waiting], and the keyring's question was refused or ran out, or it isn't there at all.
pub fn silent() -> bool {
    STORE.with(|s| s.borrow().silent)
}

pub fn unreadable() -> bool {
    STORE.with(|s| s.borrow().unreadable)
}

pub fn state(id: &str) -> Option<DeviceState> {
    STORE.with(|s| s.borrow().states.get(id).cloned())
}

pub fn states() -> HashMap<String, DeviceState> {
    STORE.with(|s| s.borrow().states.clone())
}

fn publish(list: Vec<SavedDevice>, unreadable: bool) {
    *SNAPSHOT.lock().unwrap() = list.clone();
    STORE.with(|s| {
        let mut s = s.borrow_mut();
        s.devices = list;
        s.unreadable = unreadable;
        s.loaded = true;
    });
    notify();
}

fn set_state(id: &str, f: impl FnOnce(&mut DeviceState)) {
    let changed = STORE.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.states.entry(id.to_string()).or_default();
        let before = st.clone();
        f(st);
        *st != before
    });
    if changed {
        notify();
    }
}

/// The stored text, as it is on the phone.
enum Raw {
    Missing,
    /// It is there, but can't be read, or is no text at all.
    Unreadable,
    Text(String),
}

fn read_raw() -> Raw {
    match crate::intact::bytes(&path()) {
        Ok(None) => Raw::Missing,
        Ok(Some(b)) => String::from_utf8(b).map_or(Raw::Unreadable, Raw::Text),
        Err(_) => Raw::Unreadable,
    }
}

/// What there is to show of a stored text.
#[derive(Debug, PartialEq)]
enum Opened {
    List(Vec<SavedDevice>),
    /// Sealed, and the keyring didn't answer: that says nothing about the list, it may open in a moment.
    Wait,
    /// Sealed, and the keyring has no key for it, or one that doesn't fit: only now there's a "Start empty".
    Shut,
}

fn opened(raw: &str, key: &Result<Option<[u8; 32]>, keys::NoAnswer>) -> Opened {
    if raw.starts_with(PREFIX) && *key == Err(keys::NoAnswer::Silent) {
        return Opened::Wait;
    }
    read_text(raw, key.ok().flatten()).map_or(Opened::Shut, Opened::List)
}

/// What a stored text holds: the list, or None when it's sealed and can't be opened.
fn read_text(raw: &str, key: Option<[u8; 32]>) -> Option<Vec<SavedDevice>> {
    let plain = if let Some(body) = raw.strip_prefix(PREFIX) {
        let k = key?;
        String::from_utf8(keys::open(&k, &crypto::unb64(body)?)?).ok()?
    } else {
        raw.to_string()
    };
    let mut list = crate::intact::parse::<Vec<SavedDevice>>(&path(), plain.as_bytes()).0;
    // (Of a damaged row there may be too little left to be a device.)
    list.retain(|d| !d.id.is_empty() && !d.ip.is_empty());
    Some(list)
}

/// `plain` as it goes to disk: sealed (checked by opening it again). None without a key: then nothing is
/// written, and never unencrypted.
fn seal_text(plain: &str, key: Option<[u8; 32]>) -> Option<String> {
    let k = key?;
    let text = format!("{PREFIX}{}", crypto::b64(&keys::seal(&k, plain.as_bytes())));
    (keys::open(&k, &crypto::unb64(text.strip_prefix(PREFIX)?)?).as_deref() == Some(plain.as_bytes())).then_some(text)
}

/// Only a key that is in memory: the main thread doesn't wait for the keyring.
fn key_at_hand() -> Option<[u8; 32]> {
    keys::cached(keys::DATA).then(|| keys::get(keys::DATA, false)).flatten()
}

thread_local! {
    /// The list isn't on disk, and [save_later] is at it.
    static SAVING_LATER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What to say when the list couldn't be written now, but is as soon as that works.
fn not_saved() -> &'static str {
    if keys::cached(keys::DATA) {
        t("Not saved yet: this phone's storage may be full. TapoCtrl keeps trying.")
    } else {
        t("Not saved yet: the keyring doesn't answer. TapoCtrl keeps trying.")
    }
}

/// What to say when [remove] said no.
pub fn not_removed() -> &'static str {
    if keys::cached(keys::DATA) {
        t("Not removed: this couldn't be saved. Is this phone's storage full?")
    } else {
        t("Not removed: this phone's keyring doesn't answer. Try again later.")
    }
}

/// The keyring didn't answer, or the disk is full: the list is written as soon as it can be. You're told once.
fn save_later() {
    if SAVING_LATER.with(|c| c.replace(true)) {
        return;
    }
    if let Some(w) = crate::ui::window::Window::current() {
        w.toast(not_saved());
    }
    rt::spawn_local(async {
        let mut wait = 5;
        loop {
            let key = blocking(|| keys::get(keys::DATA, true)).await;
            // (A list that turned out to be unreadable is never written over.)
            if unreadable() || (key.is_some() && write(&devices())) {
                break;
            }
            gtk::glib::timeout_future_seconds(wait).await;
            wait = (wait * 2).min(600);
        }
        SAVING_LATER.with(|c| c.set(false));
    });
}

/// Reads the list: the key first, off the main thread (made at the first start), then the list. False: it's
/// sealed and the keyring didn't answer, which says nothing about the list.
async fn read_list() -> bool {
    let (raw, key) = blocking(|| {
        let key = keys::find(keys::DATA, true);
        (read_raw(), key)
    })
    .await;
    // (Read by "Try again" meanwhile.)
    if loaded() {
        return true;
    }
    match raw {
        Raw::Missing => publish(vec![], false),
        Raw::Unreadable => publish(vec![], true),
        Raw::Text(raw) => match opened(&raw, &key) {
            Opened::Wait => {
                STORE.with(|s| {
                    let mut s = s.borrow_mut();
                    (s.waiting, s.silent) = (true, true);
                });
                notify();
                return false;
            }
            Opened::List(list) => {
                publish(list.clone(), false);
                // A list from before encryption: replaced by its encrypted copy.
                if !raw.starts_with(PREFIX) && matches!(key, Ok(Some(_))) {
                    write(&list);
                }
            }
            Opened::Shut => publish(vec![], true),
        },
    }
    true
}

/// Reads the list at start, and goes on asking a keyring that doesn't answer (without another question about its
/// password, see guard.rs).
pub fn start() {
    // Mostly it's there before anything could be read.
    gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(1), || {
        if !loaded() {
            STORE.with(|s| s.borrow_mut().waiting = true);
            notify();
        }
    });
    rt::spawn_local(async {
        let mut wait = 3;
        while !loaded() && !read_list().await {
            gtk::glib::timeout_future_seconds(wait).await;
            wait = (wait * 2).min(30);
        }
        seed_for_testing();
    });
}

/// Testing hook: TAPOCTRL_SEED="ip|name;ip|name" adds those devices when the list is empty (with
/// TAPOCTRL_TEST_LOOPBACK, for the simulated devices), so screens can be checked without typing.
fn seed_for_testing() {
    // TAPOCTRL_TEST_STREAM="N|file.ts[|password][|type3][|drop=PARTS][|builtin]": a stand-in for the stream
    // port of the simulated camera 127.0.0.N (on 127.0.0.1:18800+N), playing the transport stream
    // in the file as a camera would send it. Test runs only; never a real camera.
    #[cfg(feature = "testhooks")]
    if let Ok(v) = crate::test_env("TAPOCTRL_TEST_STREAM") {
        let p: Vec<&str> = v.split('|').collect();
        if let (Some(n), Some(file)) = (p.first().and_then(|n| n.parse::<u16>().ok()), p.get(1)) {
            let cam = crate::tapo::stream::standin::Camera {
                password: p.get(2).filter(|x| !x.is_empty() && !x.contains('=') && **x != "type3" && **x != "builtin").map(|x| x.to_string()).unwrap_or_else(|| "Example-Pass-1".into()),
                type3: p.contains(&"type3"),
                drop_after: p.iter().find_map(|x| x.strip_prefix("drop=")).and_then(|x| x.parse().ok()).unwrap_or(0),
                builtin: p.contains(&"builtin"),
                // About 900 kbit/s, as a camera sends it.
                part_ms: 67,
            };
            match std::fs::read(file).map(|ts| crate::tapo::stream::standin::start(18800 + n, cam, ts)) {
                Ok(Ok(port)) => eprintln!("TEST stream stand-in on 127.0.0.1:{port}"),
                e => eprintln!("TEST stream stand-in failed: {e:?}"),
            }
        }
    }
    // TAPOCTRL_SEED_ACCOUNT="email|password": a test account for the simulated devices, when none is saved.
    if let Some((e, p)) = crate::test_env("TAPOCTRL_SEED_ACCOUNT").ok().and_then(|v| v.split_once('|').map(|(a, b)| (a.to_string(), b.to_string()))) {
        if !account::saved() {
            rt::spawn_local(async move {
                devices_blocking_save(e, p).await;
            });
        }
    }
    let Ok(seed) = crate::test_env("TAPOCTRL_SEED") else { return };
    if !devices().is_empty() {
        return;
    }
    let list: Vec<SavedDevice> = seed
        .split(';')
        .filter_map(|p| {
            let f: Vec<&str> = p.split('|').collect();
            let ip = lan::parse(f.first()?)?.to_string();
            Some(SavedDevice { id: new_id(), ip, name: f.get(1).unwrap_or(&"").to_string(), kind_type: f.get(2).unwrap_or(&"").to_string(), cert_sha256: f.get(3).unwrap_or(&"").to_string(), ..Default::default() })
        })
        .collect();
    save(|_| list.clone());
}

async fn devices_blocking_save(e: String, p: String) {
    blocking(move || account::save(&e, &p, false)).await;
    refresh_all().await;
}

/// Tries to open a list that couldn't be opened again.
pub fn retry() {
    super::guard::ask_again();
    if waiting() {
        STORE.with(|s| s.borrow_mut().silent = false);
        notify();
        rt::spawn_local(async {
            read_list().await;
        });
        return;
    }
    if !unreadable() {
        return;
    }
    rt::spawn_local(async {
        let (raw, key) = blocking(|| {
            keys::forget(keys::DATA);
            (read_raw(), keys::get(keys::DATA, false))
        })
        .await;
        match raw {
            Raw::Missing => publish(vec![], false),
            Raw::Unreadable => {}
            Raw::Text(r) => {
                if let Some(list) = read_text(&r, key) {
                    publish(list, false);
                }
            }
        }
    });
}

/// Gives up on a list that can't be opened and starts empty. With `keep` the sealed text is set aside
/// (devices.json.unreadable) instead of deleted.
pub async fn start_empty(keep: bool) {
    super::guard::ask_again();
    if !unreadable() {
        return;
    }
    let p = path();
    if keep {
        // (An earlier one stays.)
        let aside = (1..).map(|n| p.with_extension(if n == 1 { "json.unreadable".to_string() } else { format!("json.unreadable-{n}") })).find(|a| !a.exists());
        if !aside.is_some_and(|a| std::fs::rename(&p, a).is_ok()) {
            return;
        }
    } else {
        let _ = std::fs::remove_file(&p);
    }
    // A key that still works stays; one that's gone makes way for a new one.
    blocking(|| {
        if keys::get(keys::DATA, false).is_none() {
            keys::get(keys::DATA, true);
        }
    })
    .await;
    publish(vec![], false);
}

fn write(list: &[SavedDevice]) -> bool {
    serde_json::to_string(list).ok().and_then(|j| seal_text(&j, key_at_hand())).is_some_and(|t| prefs::write_atomic(&path(), t.as_bytes()).is_ok())
}

/// Changes the saved list. Never over a list that couldn't be opened. False: it isn't on disk (it counts until
/// TapoCtrl closes).
pub fn save(f: impl FnOnce(Vec<SavedDevice>) -> Vec<SavedDevice>) -> bool {
    if unreadable() || !loaded() {
        return false;
    }
    let next = f(devices());
    let ok = write(&next);
    publish(next, false);
    if !ok {
        save_later();
    }
    ok
}

pub fn new_id() -> String {
    let b = crypto::random(16);
    let h = crypto::hex(&b);
    format!("{}-{}-4{}-{}-{}", &h[..8], &h[8..12], &h[13..16], &h[16..20], &h[20..32])
}

pub fn norm_mac(m: &str) -> String {
    m.to_uppercase().replace('-', ":")
}

// ---------------------------------------------------------------- clients

/// Runs `f` on Tokio's blocking pool and returns its result to the GTK main loop.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    rt::run(async move { tokio::task::spawn_blocking(f).await.expect("blocking task") }).await
}

fn snapshot_find(f: impl Fn(&SavedDevice) -> bool) -> Option<SavedDevice> {
    SNAPSHOT.lock().unwrap().iter().find(|d| f(d)).cloned()
}

/// Plugs, bulbs, strips, switches and hubs: KLAP, or securePassthrough on older firmware.
fn client(ip: &str) -> Option<Arc<SmartClient>> {
    let addr = lan::parse(ip)?;
    let mut m = CLIENTS.lock().unwrap();
    let m = m.get_or_insert_with(HashMap::new);
    let ip2 = ip.to_string();
    let ip3 = ip.to_string();
    Some(
        m.entry(ip.to_string())
            .or_insert_with(|| {
                Arc::new(SmartClient::new(
                    addr,
                    Arc::new(account::hashes),
                    Arc::new(account::parts),
                    Arc::new(move || snapshot_find(|d| d.ip == ip2 && !d.is_camera()).map(|d| d.protocol)),
                    Arc::new(move || snapshot_find(|d| d.ip == ip3).map(|d| d.login_version).filter(|v| *v > 0)),
                ))
            })
            .clone(),
    )
}

/// Cameras: HTTPS trusting only the certificate you confirmed for this address.
fn camera_client(ip: &str) -> Option<Arc<CameraClient>> {
    let addr = lan::parse(ip)?;
    let mut m = CAMERAS.lock().unwrap();
    let m = m.get_or_insert_with(HashMap::new);
    let ip2 = ip.to_string();
    Some(m.entry(ip.to_string()).or_insert_with(|| Arc::new(CameraClient::new(addr, Arc::new(move || snapshot_find(|d| d.ip == ip2 && d.is_camera()).map(|d| d.cert_sha256)), Arc::new(account::parts)))).clone())
}

fn drop_camera_client(ip: &str) {
    if let Some(c) = CAMERAS.lock().unwrap().as_mut().and_then(|m| m.remove(ip)) {
        c.reset();
    }
}

/// Somebody asks for a refresh: a sign-in that a device refused goes out once more.
pub fn ask_again() {
    // (Closed once, the keyring's own password prompt comes back when somebody asks for something that needs it.)
    super::guard::ask_again();
    if let Some(m) = CLIENTS.lock().unwrap().as_ref() {
        m.values().for_each(|c| c.ask_again());
    }
    if let Some(m) = CAMERAS.lock().unwrap().as_ref() {
        m.values().for_each(|c| c.ask_again());
    }
}

/// Forgets every open session (after the account changes).
pub fn reset_sessions() {
    if let Some(m) = CLIENTS.lock().unwrap().take() {
        m.values().for_each(|c| c.reset());
    }
    if let Some(m) = CAMERAS.lock().unwrap().take() {
        m.values().for_each(|c| c.reset());
    }
    let ids: Vec<String> = STORE.with(|s| s.borrow().states.keys().cloned().collect());
    for id in ids {
        set_state(&id, |s| s.error = None);
    }
}

// ---------------------------------------------------------------- adding

/// Reads the certificate a camera presents (the handshake stops there; nothing is sent).
async fn camera_certificate(ip: String, hint: Option<Found>) -> Option<AddResult> {
    let addr = lan::parse(&ip)?;
    let der = blocking(move || http::fetch_leaf(addr, 4000)).await.ok()?;
    Some(AddResult::ConfirmCertificate { ip, fingerprint: http::fingerprint(&der), hint })
}

/// Adds a device by address. It's added when it answers, even if the account doesn't fit yet. A camera
/// (from the scan, or an address that answers only on HTTPS) first returns ConfirmCertificate.
pub async fn add(ip: &str, hint: Option<Found>) -> AddResult {
    let Some(addr) = lan::parse(ip) else { return AddResult::NotLocal };
    let text = addr.to_string();
    if devices().iter().any(|d| d.ip == text) {
        return AddResult::AlreadyAdded;
    }
    if hint.as_ref().is_some_and(|h| h.camera()) {
        return camera_certificate(text.clone(), hint).await.unwrap_or(AddResult::CameraNoAnswer(text));
    }
    let Some(c) = client(&text) else { return AddResult::NotLocal };
    let c2 = c.clone();
    let info = match blocking(move || reads::info(c2.as_ref())).await {
        Ok(i) => Some(i),
        Err(TapoError::Unreachable(_)) => {
            // No plug or bulb there: a camera answers only on HTTPS.
            return if hint.is_none() { camera_certificate(text, None).await.unwrap_or(AddResult::NoAnswer) } else { AddResult::NoAnswer };
        }
        Err(TapoError::NoAccount) => {
            // No account, so nothing was sent. Typed by address: if it isn't a KLAP device (the probe sends
            // only a random seed), it may be a camera.
            if hint.is_none() && !blocking(move || klap::probe(addr, 1500, 2500)).await {
                if let Some(r) = camera_certificate(text.clone(), None).await {
                    return r;
                }
            }
            None
        }
        Err(_) => None,
    };
    if let Some(mac) = info.as_ref().and_then(|i| i.mac.clone()) {
        if let Some(old) = devices().into_iter().find(|d| !d.mac.is_empty() && d.mac.eq_ignore_ascii_case(&mac)) {
            // The same device at a new address: just move it.
            let t2 = text.clone();
            let oid = old.id.clone();
            save(|list| list.into_iter().map(|mut d| { if d.id == oid { d.ip = t2.clone(); } d }).collect());
            let i2 = info.clone();
            set_state(&old.id, |s| *s = DeviceState { info: i2, updated_at: now_ms(), ..Default::default() });
            let mut moved = old;
            moved.ip = text;
            return AddResult::Added(moved);
        }
    }
    let d = SavedDevice {
        id: new_id(),
        ip: text,
        name: info.as_ref().map(|i| i.nickname.clone()).unwrap_or_default(),
        model: info.as_ref().map(|i| i.model.clone()).or_else(|| hint.as_ref().and_then(|h| h.model.clone())).unwrap_or_default(),
        kind_type: info.as_ref().map(|i| i.kind_type.clone()).or_else(|| hint.as_ref().and_then(|h| h.kind_type.clone())).unwrap_or_default(),
        mac: info.as_ref().and_then(|i| i.mac.clone()).or_else(|| hint.as_ref().and_then(|h| h.mac.clone())).unwrap_or_default(),
        login_version: hint.as_ref().and_then(|h| h.login_version).unwrap_or(0),
        protocol: if info.is_some() { c.protocol().unwrap_or(saved_protocol::UNKNOWN).to_string() } else { String::new() },
        ..Default::default()
    };
    let d2 = d.clone();
    save(move |mut list| {
        list.push(d2);
        list
    });
    let has_info = info.is_some();
    set_state(&d.id, |s| *s = DeviceState { updated_at: if has_info { now_ms() } else { 0 }, info, ..Default::default() });
    if !has_info {
        refresh(&d.id).await;
    }
    AddResult::Added(d)
}

/// Adds a camera after you confirmed its certificate's fingerprint: saved with it, then read.
pub async fn add_camera(ip: &str, fingerprint: &str, hint: Option<Found>) -> AddResult {
    let Some(addr) = lan::parse(ip) else { return AddResult::NotLocal };
    let text = addr.to_string();
    if devices().iter().any(|d| d.ip == text) {
        return AddResult::AlreadyAdded;
    }
    let mac = hint.as_ref().and_then(|h| h.mac.clone()).unwrap_or_default();
    let old = if mac.is_empty() { None } else { devices().into_iter().find(|d| d.is_camera() && !d.mac.is_empty() && norm_mac(&d.mac) == norm_mac(&mac)) };
    if let Some(old) = old {
        // The same camera at a new address: moved, with the certificate you just confirmed.
        let (t2, fp, oid) = (text.clone(), fingerprint.to_string(), old.id.clone());
        save(|list| list.into_iter().map(|mut d| { if d.id == oid { d.ip = t2.clone(); d.cert_sha256 = fp.clone(); } d }).collect());
        drop_camera_client(&old.ip);
        refresh(&old.id).await;
        let mut moved = old;
        moved.ip = text;
        moved.cert_sha256 = fingerprint.to_string();
        return AddResult::Added(moved);
    }
    let d = SavedDevice {
        id: new_id(),
        ip: text.clone(),
        model: hint.as_ref().and_then(|h| h.model.clone()).unwrap_or_default(),
        kind_type: hint.as_ref().and_then(|h| h.kind_type.clone()).filter(|t| t.to_uppercase().contains("CAMERA")).unwrap_or_else(|| CAMERA_TYPE.into()),
        mac,
        cert_sha256: fingerprint.to_string(),
        ..Default::default()
    };
    let d2 = d.clone();
    save(move |mut l| {
        l.push(d2);
        l
    });
    drop_camera_client(&text);
    refresh(&d.id).await;
    AddResult::Added(d)
}

/// False: not on disk (full), so the device is still in the list.
pub fn remove(id: &str) -> bool {
    if unreadable() || !loaded() {
        return false;
    }
    let next: Vec<_> = devices().into_iter().filter(|d| d.id != id).collect();
    if !write(&next) {
        return false;
    }
    publish(next, false);
    STORE.with(|s| s.borrow_mut().states.remove(id));
    notify();
    true
}

/// "Forgot PIN?": the list goes too, even one that couldn't be opened.
pub fn clear_all() {
    let _ = std::fs::remove_file(path());
    STORE.with(|s| s.borrow_mut().states.clear());
    publish(vec![], false);
    reset_sessions();
}

// ---------------------------------------------------------------- reading

/// Asks every device for its state at once.
pub async fn refresh_all() {
    let ids: Vec<String> = devices().into_iter().map(|d| d.id).collect();
    futures_util::future::join_all(ids.iter().map(|id| refresh(id))).await;
}

pub async fn refresh(id: &str) {
    let Some(d) = device(id) else { return };
    if d.is_camera() {
        return refresh_camera(&d).await;
    }
    let Some(c) = client(&d.ip) else { return };
    set_state(id, |s| s.busy = true);
    let known = state(id).and_then(|s| s.components);
    let c2 = c.clone();
    // Its info, which features it has (asked once), then its sockets or sensors.
    let r = blocking(move || -> TResult<(DeviceInfo, Vec<String>, Option<Vec<ChildInfo>>)> {
        let info = reads::info(c2.as_ref())?;
        let comps = match known {
            Some(k) => k,
            None => match reads::components(c2.as_ref()) {
                Ok(k) => k,
                Err(TapoError::DeviceError(..)) => vec![],
                Err(e) => return Err(e),
            },
        };
        let children = if comps.iter().any(|x| x == components::CHILD_DEVICE) {
            match reads::children(c2.as_ref()) {
                Ok(k) => Some(k),
                Err(TapoError::DeviceError(..)) => Some(vec![]),
                Err(e) => return Err(e),
            }
        } else {
            None
        };
        Ok((info, comps, children))
    })
    .await;
    match r {
        Ok((info, comps, children)) => {
            let legacy = c.uses_legacy();
            let i2 = info.clone();
            set_state(id, |s| {
                s.info = Some(i2);
                s.error = None;
                s.busy = false;
                s.updated_at = now_ms();
                s.legacy_protocol = legacy;
                s.components = Some(comps);
                if children.is_some() {
                    s.children = children;
                }
            });
            // Remember which protocol it answered with, so a KLAP device is never downgraded later.
            if let Some(p) = c.protocol() {
                if saved_protocol::may_record(Some(&d.protocol), p) {
                    let id2 = id.to_string();
                    save(|l| l.into_iter().map(|mut x| { if x.id == id2 { x.protocol = p.to_string(); } x }).collect());
                }
            }
            // Keep the saved name, model and MAC in step with the device.
            if info.nickname != d.name || info.model != d.model || info.mac.clone().unwrap_or_default() != d.mac || info.kind_type != d.kind_type {
                let id2 = id.to_string();
                save(|l| {
                    l.into_iter()
                        .map(|mut x| {
                            if x.id == id2 {
                                x.name = info.nickname.clone();
                                x.model = info.model.clone();
                                x.kind_type = info.kind_type.clone();
                                if let Some(m) = &info.mac {
                                    x.mac = m.clone();
                                }
                            }
                            x
                        })
                        .collect()
                });
            }
        }
        Err(e) => set_state(id, |s| {
            s.error = Some(e);
            s.busy = false;
        }),
    }
}

/// A camera's info, privacy mode, features and saved positions. Only reads.
async fn refresh_camera(d: &SavedDevice) {
    let Some(c) = camera_client(&d.ip) else { return };
    set_state(&d.id, |s| s.busy = true);
    let known = state(&d.id).and_then(|s| s.camera.map(|c| c.components)).filter(|c| !c.is_empty());
    let r = blocking(move || reads::camera(c.as_ref(), known)).await;
    match r {
        Ok(cam) => {
            let c2 = cam.clone();
            set_state(&d.id, |s| {
                s.camera = Some(c2);
                s.error = None;
                s.busy = false;
                s.updated_at = now_ms();
            });
            let mac = cam.mac.clone().unwrap_or_default();
            if (!cam.name.trim().is_empty() && cam.name != d.name) || (!cam.model.trim().is_empty() && cam.model != d.model) || (!mac.trim().is_empty() && mac != d.mac) {
                let id2 = d.id.clone();
                save(|l| {
                    l.into_iter()
                        .map(|mut x| {
                            if x.id == id2 {
                                if !cam.name.trim().is_empty() {
                                    x.name = cam.name.clone();
                                }
                                if !cam.model.trim().is_empty() {
                                    x.model = cam.model.clone();
                                }
                                if !mac.trim().is_empty() {
                                    x.mac = mac.clone();
                                }
                            }
                            x
                        })
                        .collect()
                });
            }
        }
        Err(e) => set_state(&d.id, |s| {
            s.error = Some(e);
            s.busy = false;
        }),
    }
}

/// The device's own settings and usage time, for its page. Only reads, and only what it has.
pub async fn refresh_settings(id: &str) {
    let Some(d) = device(id) else { return };
    let Some(c) = client(&d.ip) else { return };
    let Some(st) = state(id) else { return };
    if st.components.is_none() {
        return;
    }
    let has = |k: &str| st.has(k);
    let (led, auto, usage, presets, effects) = (has(components::LED), has(components::AUTO_OFF), has(components::DEVICE_USAGE), has(components::PRESET), has(components::BULB_EFFECT));
    let r = blocking(move || {
        let c = c.as_ref();
        (
            if led { reads::led(c).ok() } else { None },
            if auto { reads::auto_off(c).ok() } else { None },
            if usage { reads::usage(c).ok() } else { None },
            if presets { reads::presets(c).ok() } else { None },
            if effects { reads::bulb_effects(c).ok() } else { None },
        )
    })
    .await;
    set_state(id, |s| {
        if r.0.is_some() {
            s.led = r.0;
        }
        if r.1.is_some() {
            s.auto_off = r.1;
        }
        if r.2.is_some() {
            s.usage = r.2;
        }
        if r.3.is_some() {
            s.presets = r.3;
        }
        if r.4.is_some() {
            s.bulb_effects = r.4;
        }
    });
}

/// Energy for plugs that measure it; remembers when a device doesn't.
pub async fn refresh_energy(id: &str) {
    let Some(d) = device(id) else { return };
    let Some(c) = client(&d.ip) else { return };
    if state(id).and_then(|s| s.energy_supported) == Some(false) {
        return;
    }
    match blocking(move || reads::energy(c.as_ref())).await {
        Ok(u) => set_state(id, |s| {
            s.energy = Some(u);
            s.energy_supported = Some(true);
        }),
        Err(TapoError::DeviceError(..)) => set_state(id, |s| s.energy_supported = Some(false)),
        Err(_) => {}
    }
}

/// An energy graph. Only reads (get_energy_data, get_energy_usage).
pub async fn energy_history(id: &str, range: energy::Range) -> TResult<Series> {
    let c = device(id).and_then(|d| client(&d.ip)).ok_or(TapoError::NotLocal)?;
    let now = energy::DateTime::now();
    blocking(move || energy::read(c.as_ref(), range, now)).await
}

/// A hub sensor's last 24 hours, from its own record.
pub async fn climate_history(id: &str, child_id: &str) -> TResult<crate::tapo::climate::History> {
    let c = device(id).and_then(|d| client(&d.ip)).ok_or(TapoError::NotLocal)?;
    let (child, now) = (child_id.to_string(), gtk::glib::real_time() / 1_000_000);
    blocking(move || crate::tapo::climate::read(c.as_ref(), &child, now)).await
}

pub async fn latest_firmware(id: &str) -> TResult<FirmwareInfo> {
    let c = device(id).and_then(|d| client(&d.ip)).ok_or(TapoError::NotLocal)?;
    blocking(move || reads::latest_firmware(c.as_ref())).await
}

pub async fn download_state(id: &str) -> TResult<DownloadState> {
    let c = device(id).and_then(|d| client(&d.ip)).ok_or(TapoError::NotLocal)?;
    blocking(move || reads::download_state(c.as_ref())).await
}

/// get_device_info without touching the shown state (used while a device restarts).
pub async fn probe_info(id: &str) -> Option<DeviceInfo> {
    let c = device(id).and_then(|d| client(&d.ip))?;
    blocking(move || {
        let r = reads::info(c.as_ref());
        if r.is_err() {
            c.reset();
        }
        r.ok()
    })
    .await
}

// ---------------------------------------------------------------- changing (only from a tap)

async fn send(id: &str, method: &'static str, params: Option<Value>) -> TResult<Value> {
    let c = device(id).and_then(|d| client(&d.ip)).ok_or(TapoError::NotLocal)?;
    blocking(move || c.call(method, params)).await
}

/// set_device_info, then the new state. Only from a tap on that device's own control.
pub async fn set(id: &str, params: Value) -> Option<TapoError> {
    match send(id, methods::SET_DEVICE_INFO, Some(params)).await {
        Ok(_) => {
            refresh(id).await;
            None
        }
        Err(e) => {
            set_state(id, |s| s.error = Some(e.clone()));
            Some(e)
        }
    }
}

pub async fn set_on(id: &str, on: bool) -> Option<TapoError> {
    // Shown at once; the refresh after it corrects it if the device disagrees.
    set_state(id, |s| {
        if let Some(i) = s.info.as_mut() {
            i.on = Some(on);
        }
    });
    set(id, json!({"device_on": on})).await
}

pub async fn rename(id: &str, name: &str) -> Option<TapoError> {
    let e = set(id, json!({"nickname": model::to_b64(name)})).await;
    if e.is_none() {
        let (id2, n) = (id.to_string(), name.to_string());
        save(|l| l.into_iter().map(|mut x| { if x.id == id2 { x.name = n.clone(); } x }).collect());
    }
    e
}

/// One socket of a power strip (or a switch on a hub), through its parent with control_child.
pub async fn set_child_on(id: &str, child_id: &str, on: bool) -> Option<TapoError> {
    let cid = child_id.to_string();
    set_state(id, |s| {
        if let Some(kids) = s.children.as_mut() {
            kids.iter_mut().filter(|k| k.device_id == cid).for_each(|k| k.on = Some(on));
        }
    });
    let params = json!({"device_id": child_id, "requestData": {"method": methods::SET_DEVICE_INFO, "params": {"device_on": on}}});
    let r = send(id, methods::CONTROL_CHILD, Some(params)).await.and_then(|v| model::check_child_reply(&v));
    refresh(id).await;
    r.err()
}

/// A saved light preset: set_device_info with its brightness and colour.
pub async fn apply_preset(id: &str, p: &LightPreset) -> Option<TapoError> {
    let mut v = json!({"brightness": p.brightness});
    if let (Some(h), Some(s)) = (p.hue, p.saturation) {
        if p.color_temp.is_none_or(|t| t == 0) {
            v["hue"] = json!(h);
            v["saturation"] = json!(s);
            v["color_temp"] = json!(0);
            return set(id, v).await;
        }
    }
    if let Some(t) = p.color_temp {
        v["color_temp"] = json!(t);
    }
    set(id, v).await
}

/// A light strip effect on (`name`) or off (None), at the strip's brightness.
pub async fn set_strip_effect(id: &str, name: Option<&str>) -> Option<TapoError> {
    let info = state(id).and_then(|s| s.info);
    let effects = model::strip_effects();
    let current = info.as_ref().and_then(|i| i.effect.as_ref()).and_then(|e| e.name.clone());
    let chosen = match name {
        Some(n) => effects.iter().find(|e| model::effect_name(e) == n).cloned(),
        None => effects.iter().find(|e| Some(model::effect_name(e)) == current).or(effects.first()).cloned(),
    }?;
    let req = model::strip_effect_request(&chosen, name.is_some(), info.and_then(|i| i.brightness));
    match send(id, methods::SET_LIGHTING_EFFECT, Some(req)).await {
        Ok(_) => {
            refresh(id).await;
            None
        }
        Err(e) => Some(e),
    }
}

/// A colour bulb's effect on (`effect_id`) or off (None).
pub async fn set_bulb_effect(id: &str, effect_id: Option<&str>) -> Option<TapoError> {
    let mut p = json!({"enable": effect_id.is_some()});
    if let Some(e) = effect_id {
        p["id"] = json!(e);
    }
    match send(id, methods::SET_DYNAMIC_LIGHT_EFFECT_RULE_ENABLE, Some(p)).await {
        Ok(_) => {
            refresh(id).await;
            None
        }
        Err(e) => Some(e),
    }
}

/// The status light on or off (set_led_info with the rule changed).
pub async fn set_led(id: &str, on: bool) -> Option<TapoError> {
    let mut raw = state(id).and_then(|s| s.led.map(|l| l.raw))?;
    raw.insert("led_rule".into(), json!(if on { "always" } else { "never" }));
    match send(id, methods::SET_LED_INFO, Some(Value::Object(raw))).await {
        Ok(_) => {
            refresh_settings(id).await;
            None
        }
        Err(e) => Some(e),
    }
}

/// Auto-off on or off, and after how many minutes.
pub async fn set_auto_off(id: &str, enabled: bool, minutes: i64) -> Option<TapoError> {
    match send(id, methods::SET_AUTO_OFF_CONFIG, Some(json!({"enable": enabled, "delay_min": minutes.clamp(1, 24 * 60)}))).await {
        Ok(_) => {
            refresh_settings(id).await;
            None
        }
        Err(e) => Some(e),
    }
}

/// Tells the device to download and install the update it found itself (no parameters: TapoCtrl never
/// passes an address). Only after the confirmation dialog.
pub async fn start_firmware_download(id: &str) -> TResult<()> {
    send(id, methods::FW_DOWNLOAD, None).await.map(|_| ())
}

async fn camera_command(id: &str, method: &'static str, params: Value) -> Option<TapoError> {
    let d = device(id).filter(|d| d.is_camera())?;
    let Some(c) = camera_client(&d.ip) else { return Some(TapoError::NotLocal) };
    blocking(move || c.call(method, Some(params))).await.err()
}

/// Privacy mode on or off. Only from a tap on the camera's privacy control.
pub async fn set_privacy(id: &str, on: bool) -> Option<TapoError> {
    set_state(id, |s| {
        if let Some(c) = s.camera.as_mut() {
            c.privacy = Some(on);
        }
    });
    let e = camera_command(id, methods::CAM_SET_LENS_MASK, camera::set_lens_mask_params(on)).await;
    refresh(id).await;
    e
}

pub async fn move_camera(id: &str, x: i64, y: i64) -> Option<TapoError> {
    camera_command(id, methods::CAM_MOTOR_MOVE, camera::move_params(x, y)).await
}

pub async fn goto_camera_preset(id: &str, preset: &str) -> Option<TapoError> {
    camera_command(id, methods::CAM_MOTOR_TO_PRESET, camera::goto_preset_params(preset)).await
}

/// Restarts the camera. Only after the confirmation dialog; never sent twice.
pub async fn reboot_camera(id: &str) -> Option<TapoError> {
    let e = camera_command(id, methods::CAM_REBOOT, camera::reboot_params()).await;
    if let Some(d) = device(id) {
        if let Some(c) = CAMERAS.lock().unwrap().as_ref().and_then(|m| m.get(&d.ip)) {
            c.reset();
        }
    }
    e
}

// ---------------------------------------------------------------- on this phone only

/// Puts a device in a room (empty: none). Nothing is sent to the device.
pub fn set_room(id: &str, room: &str) {
    let clean: String = room.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(40).collect();
    let id2 = id.to_string();
    save(|l| l.into_iter().map(|mut x| { if x.id == id2 { x.room = clean.clone(); } x }).collect());
}

/// Moves a device one place up (`by` < 0) or down in your own order.
pub fn move_device(id: &str, by: i64) {
    let id2 = id.to_string();
    save(|mut l| {
        if let Some(from) = l.iter().position(|d| d.id == id2) {
            let to = from as i64 + by;
            if to >= 0 && (to as usize) < l.len() {
                let d = l.remove(from);
                l.insert(to as usize, d);
            }
        }
        l
    });
}

/// Moves known devices whose MAC turned up at a new address in a scan. A plug or bulb only moves after a
/// KLAP read at the new address (which proves it knows your account) returns the same MAC; cameras move
/// as they are (at the new address only the confirmed certificate is trusted).
pub async fn update_addresses(found: &[Found]) {
    let by_mac: HashMap<String, Found> = found.iter().filter_map(|f| f.mac.as_ref().filter(|m| !m.is_empty()).map(|m| (norm_mac(m), f.clone()))).collect();
    if by_mac.is_empty() {
        return;
    }
    let candidates: Vec<(SavedDevice, Found)> = devices().into_iter().filter_map(|d| { let f = if d.mac.is_empty() { None } else { by_mac.get(&norm_mac(&d.mac)) }?; if f.ip == d.ip { None } else { Some((d, f.clone())) } }).collect();
    if candidates.is_empty() {
        return;
    }
    let checks = candidates.into_iter().map(|(d, f)| async move {
        if d.is_camera() {
            return Some((d.id, f));
        }
        let (ip, mac) = (f.ip.clone(), d.mac.clone());
        let ok = blocking(move || proven_at(&ip, &mac)).await;
        ok.then_some((d.id, f))
    });
    let moves: HashMap<String, Found> = futures_util::future::join_all(checks).await.into_iter().flatten().collect();
    if moves.is_empty() {
        return;
    }
    save(|l| {
        l.into_iter()
            .map(|mut d| {
                if let Some(f) = moves.get(&d.id) {
                    d.ip = f.ip.clone();
                    if !d.is_camera() {
                        d.login_version = f.login_version.unwrap_or(d.login_version);
                    }
                }
                d
            })
            .collect()
    });
}

/// A KLAP get_device_info at `ip` (only reads; never securePassthrough) answers with `mac`.
fn proven_at(ip: &str, mac: &str) -> bool {
    let Some(addr): Option<Ipv4Addr> = lan::parse(ip) else { return false };
    let c = KlapClient::new(addr, Arc::new(account::hashes));
    reads::info(&c).ok().and_then(|i| i.mac).is_some_and(|m| norm_mac(&m) == norm_mac(mac))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_keyring_says_nothing_about_the_list() {
        let k = [7u8; 32];
        let t = seal_text(r#"[{"id":"1","ip":"192.0.2.1"}]"#, Some(k)).unwrap();
        assert_eq!(opened(&t, &Err(keys::NoAnswer::Silent)), Opened::Wait);
        // It answers: there is no key, or no key of ours, or one that doesn't fit, or the right one.
        for key in [Ok(None), Err(keys::NoAnswer::NotAKey), Ok(Some([8; 32]))] {
            assert_eq!(opened(&t, &key), Opened::Shut, "{key:?}");
        }
        assert!(matches!(opened(&t, &Ok(Some(k))), Opened::List(l) if l.len() == 1));
        // What isn't encrypted needs no key.
        assert_eq!(opened("[]", &Err(keys::NoAnswer::Silent)), Opened::List(vec![]));
    }

    #[test]
    fn without_a_key_nothing_goes_to_disk() {
        assert!(seal_text("[]", None).is_none());
        let t = seal_text(r#"[{"id":"1","ip":"192.0.2.1"}]"#, Some([7; 32])).unwrap();
        assert!(t.starts_with(PREFIX) && !t.contains("192.0.2.1"));
        assert_eq!(read_text(&t, Some([7; 32])).map(|l| l.len()), Some(1));
    }

    #[test]
    fn saved_device_json_matches_android() {
        let d: SavedDevice = serde_json::from_str(r#"{"id":"1","ip":"192.0.2.1","type":"SMART.IPCAMERA","certSha256":"AA","loginVersion":2,"protocol":"klap","unknown":1}"#).unwrap();
        assert!(d.is_camera());
        assert_eq!((d.cert_sha256.as_str(), d.login_version), ("AA", 2));
        assert!(serde_json::to_string(&d).unwrap().contains("\"certSha256\":\"AA\""));
        assert_eq!(new_id().len(), 36);
        assert!(read_text("TAPOCTRL-REST1:AAAA", None).is_none());
        assert_eq!(read_text("[]", None), Some(vec![]));
    }
}
