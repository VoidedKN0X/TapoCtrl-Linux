// SPDX-License-Identifier: GPL-3.0-only
//! The Tapo local protocols and what TapoCtrl asks of devices (the Android app's `tapo` package).
//! Every call here is blocking; the app runs them on Tokio's blocking pool.

pub mod camera;
pub mod climate;
pub mod crypto;
pub mod discovery;
pub mod energy;
pub mod klap;
pub mod model;
pub mod passthrough;
pub mod scan_range;
pub mod stream;

use serde_json::{Value, json};

/// Why talking to a device failed, in words the UI can show (TapoException).
#[derive(Debug, Clone, PartialEq)]
pub enum TapoError {
    /// Not a private address: TapoCtrl never connects to it.
    NotLocal,
    /// No reply, or the connection broke.
    Unreachable(String),
    /// The device answered but doesn't accept the saved account. TapoCtrl stops there.
    WrongAccount,
    /// No account saved yet: the device isn't contacted at all.
    NoAccount,
    /// Older firmware without KLAP (then securePassthrough is used, when allowed).
    LegacyFirmware,
    /// The saved account is from before cameras and older firmware were supported.
    AccountIncomplete,
    /// Older firmware that checks the password itself, which wasn't kept.
    NeedsPassword,
    /// A camera refuses logins for a while after too many wrong ones.
    Locked(Option<i64>),
    /// A device that spoke KLAP now answers like older firmware. Nothing was sent.
    ProtocolChanged,
    /// The camera's certificate isn't the one confirmed. Nothing was sent.
    CertificateChanged,
    /// The camera asks for a login variant TapoCtrl doesn't have (which step and what, no secrets).
    Unsupported(String),
    /// The device answered with a non-zero error_code (`step`: which camera login step).
    DeviceError(i64, Option<String>),
    /// A read-only path tried to send a write. A bug, never shown as normal.
    WriteRefused(String),
}

impl TapoError {
    pub fn unreachable(e: impl std::fmt::Display) -> Self {
        TapoError::Unreachable(e.to_string())
    }
    pub fn is_account(&self) -> bool {
        matches!(self, TapoError::WrongAccount | TapoError::NoAccount | TapoError::AccountIncomplete | TapoError::NeedsPassword)
    }
}

pub type TResult<T> = Result<T, TapoError>;

/// A sign-in that a device refused after something made from the password was sent: it isn't sent again by itself (a
/// refresh, a timer, another page), because devices block after a few wrong ones. It ends with a
/// refresh by hand ([Held::ask_again], not while a camera says it is blocked), another account ([Held::clear]) or the
/// time a camera asked for.
#[derive(Default)]
pub struct Held(std::sync::Mutex<Option<(TapoError, i64)>>);

/// How long a camera that says "blocked" without a time is left alone.
pub const BLOCKED_MS: i64 = 30 * 60_000;

impl Held {
    pub fn check(&self) -> TResult<()> {
        let mut h = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some((e, until)) = h.clone() else { return Ok(()) };
        let left = until - now_ms();
        if left <= 0 {
            *h = None;
            return Ok(());
        }
        Err(match e {
            TapoError::Locked(Some(_)) => TapoError::Locked(Some(left / 1000 + 1)),
            e => e,
        })
    }
    /// [knew]: the same sign-in worked before in this run, so a refusal may be a passing one (cameras do that after a
    /// session ends): it is tried again after a while.
    pub fn refused(&self, e: &TapoError, knew: bool) {
        let ms = match e {
            TapoError::Locked(Some(s)) => s.saturating_mul(1000),
            TapoError::Locked(None) => BLOCKED_MS,
            TapoError::WrongAccount | TapoError::NeedsPassword if knew => BLOCKED_MS,
            TapoError::WrongAccount | TapoError::NeedsPassword => i64::MAX / 2,
            _ => return,
        };
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((e.clone(), now_ms().saturating_add(ms)));
    }
    /// A refresh by hand. (A camera that is blocked stays alone until its time is over: another try can make it longer.)
    pub fn ask_again(&self) {
        let mut h = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(*h, Some((TapoError::Locked(_), _))) {
            *h = None;
        }
    }
    pub fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
mod held_tests {
    use super::*;

    #[test]
    fn a_refused_sign_in_waits_for_a_tap() {
        let h = Held::default();
        assert_eq!(h.check(), Ok(()));
        // No answer isn't a refusal.
        h.refused(&TapoError::unreachable("x"), false);
        assert_eq!(h.check(), Ok(()));
        h.refused(&TapoError::WrongAccount, false);
        assert_eq!((h.check(), h.check()), (Err(TapoError::WrongAccount), Err(TapoError::WrongAccount)));
        h.ask_again();
        assert_eq!(h.check(), Ok(()));
        // The camera's own time counts down, and then it is asked again.
        h.refused(&TapoError::Locked(Some(120)), false);
        h.ask_again();
        assert!(matches!(h.check(), Err(TapoError::Locked(Some(s))) if (118..=121).contains(&s)));
        h.refused(&TapoError::Locked(Some(0)), false);
        assert_eq!(h.check(), Ok(()));
        h.refused(&TapoError::Locked(None), false);
        h.ask_again();
        assert_eq!(h.check(), Err(TapoError::Locked(None)));
        h.clear();
        assert_eq!(h.check(), Ok(()));
    }
}

/// Something that sends one Tapo method and returns its result: a device client, or a fake in tests.
pub trait Caller: Send + Sync {
    fn call(&self, method: &str, params: Option<Value>) -> TResult<Value>;
}

/// The method names (TapoMethods.kt).
pub mod methods {
    pub const GET_DEVICE_INFO: &str = "get_device_info";
    pub const GET_ENERGY_USAGE: &str = "get_energy_usage";
    pub const GET_CURRENT_POWER: &str = "get_current_power";
    pub const GET_ENERGY_DATA: &str = "get_energy_data";
    pub const GET_LATEST_FW: &str = "get_latest_fw";
    pub const GET_FW_DOWNLOAD_STATE: &str = "get_fw_download_state";
    pub const COMPONENT_NEGO: &str = "component_nego";
    pub const GET_CHILD_DEVICE_LIST: &str = "get_child_device_list";
    pub const GET_LED_INFO: &str = "get_led_info";
    pub const GET_AUTO_OFF_CONFIG: &str = "get_auto_off_config";
    pub const GET_DEVICE_USAGE: &str = "get_device_usage";
    pub const GET_PRESET_RULES: &str = "get_preset_rules";
    pub const GET_DYNAMIC_LIGHT_EFFECT_RULES: &str = "get_dynamic_light_effect_rules";

    /// Change the device: only after a tap on that device's control.
    pub const SET_DEVICE_INFO: &str = "set_device_info";
    /// Install firmware: only after the confirmation dialog. Never with parameters (no custom URL).
    pub const FW_DOWNLOAD: &str = "fw_download";
    pub const SET_LED_INFO: &str = "set_led_info";
    pub const SET_AUTO_OFF_CONFIG: &str = "set_auto_off_config";
    /// A request for one socket or child device, sent through its parent.
    pub const CONTROL_CHILD: &str = "control_child";
    pub const SET_LIGHTING_EFFECT: &str = "set_lighting_effect";
    pub const SET_DYNAMIC_LIGHT_EFFECT_RULE_ENABLE: &str = "set_dynamic_light_effect_rule_enable";

    // Cameras, each inside a multipleRequest.
    pub const CAM_GET_DEVICE_INFO: &str = "getDeviceInfo";
    pub const CAM_GET_LENS_MASK: &str = "getLensMaskConfig";
    pub const CAM_GET_COMPONENTS: &str = "getAppComponentList";
    pub const CAM_GET_PRESETS: &str = "getPresetConfig";
    pub const CAM_SET_LENS_MASK: &str = "setLensMaskConfig";
    pub const CAM_MOTOR_MOVE: &str = "motorMove";
    pub const CAM_MOTOR_TO_PRESET: &str = "motorMoveToPreset";
    pub const CAM_REBOOT: &str = "rebootDevice";

    /// The one list of methods TapoCtrl may send without you tapping a control.
    pub const READS: &[&str] = &[
        GET_DEVICE_INFO,
        GET_ENERGY_USAGE,
        GET_CURRENT_POWER,
        GET_ENERGY_DATA,
        GET_LATEST_FW,
        GET_FW_DOWNLOAD_STATE,
        COMPONENT_NEGO,
        GET_CHILD_DEVICE_LIST,
        GET_LED_INFO,
        GET_AUTO_OFF_CONFIG,
        GET_DEVICE_USAGE,
        GET_PRESET_RULES,
        GET_DYNAMIC_LIGHT_EFFECT_RULES,
        CAM_GET_DEVICE_INFO,
        CAM_GET_LENS_MASK,
        CAM_GET_COMPONENTS,
        CAM_GET_PRESETS,
    ];

    pub fn is_read(m: &str) -> bool {
        READS.contains(&m)
    }

    /// A hub sensor's own record of the last 24 hours (T310, T315). Read-only; asked through the hub.
    pub const GET_TEMP_HUMIDITY_RECORDS: &str = "get_temp_humidity_records";
    /// What may be asked of a child through its parent without anyone tapping a control.
    pub const CHILD_READS: &[&str] = &[GET_TEMP_HUMIDITY_RECORDS];

    /// Whether the parameters of a control_child wrap nothing but a method of [CHILD_READS] without
    /// parameters of its own.
    pub fn is_child_read(params: Option<&serde_json::Value>) -> bool {
        let Some(data) = params.and_then(|p| p.get("requestData")).and_then(|d| d.as_object()) else { return false };
        data.get("method").and_then(|m| m.as_str()).is_some_and(|m| CHILD_READS.contains(&m))
            && data.keys().all(|k| k == "method" || k == "params")
            && data.get("params").is_none_or(|p| p.as_object().is_some_and(|o| o.is_empty()))
    }
}

/// A view of a caller that can only send [methods::READS] and, through a parent, [methods::CHILD_READS]. Everything TapoCtrl does on its own (start,
/// refresh, adding a device, the device pages, energy, firmware check) goes through it.
pub struct ReadOnly<'a>(pub &'a dyn Caller);

impl ReadOnly<'_> {
    pub fn call(&self, method: &str, params: Option<Value>) -> TResult<Value> {
        if !methods::is_read(method) && !(method == methods::CONTROL_CHILD && methods::is_child_read(params.as_ref())) {
            return Err(TapoError::WriteRefused(method.to_string()));
        }
        self.0.call(method, params)
    }
}

/// The read paths: what TapoCtrl asks a device without being told to change anything (DeviceReads).
pub mod reads {
    use super::model::*;
    use super::*;

    pub fn info(c: &dyn Caller) -> TResult<DeviceInfo> {
        Ok(DeviceInfo::parse(&ReadOnly(c).call(methods::GET_DEVICE_INFO, None)?))
    }

    pub fn energy(c: &dyn Caller) -> TResult<EnergyUsage> {
        let r = ReadOnly(c);
        let mut usage = EnergyUsage::parse(&r.call(methods::GET_ENERGY_USAGE, None)?);
        if let Ok(v) = r.call(methods::GET_CURRENT_POWER, None) {
            if let Some(w) = EnergyUsage::parse_power_w(&v) {
                usage.power_w = Some(w);
            }
        }
        Ok(usage)
    }

    pub fn components(c: &dyn Caller) -> TResult<Vec<String>> {
        Ok(parse_components(&ReadOnly(c).call(methods::COMPONENT_NEGO, None)?))
    }

    /// Every child (socket, sensor, switch), page by page (the device sends up to 10 at a time).
    pub fn children(c: &dyn Caller) -> TResult<Vec<ChildInfo>> {
        let r = ReadOnly(c);
        let mut all = vec![];
        let mut start = 0usize;
        for _ in 0..10 {
            let (page, sum) = ChildInfo::parse_page(&r.call(methods::GET_CHILD_DEVICE_LIST, Some(json!({"start_index": start})))?);
            let n = page.len();
            all.extend(page);
            start += n;
            if n == 0 || start >= sum {
                break;
            }
        }
        Ok(all)
    }

    pub fn led(c: &dyn Caller) -> TResult<LedInfo> {
        Ok(LedInfo::parse(&ReadOnly(c).call(methods::GET_LED_INFO, None)?))
    }

    pub fn auto_off(c: &dyn Caller) -> TResult<AutoOffConfig> {
        Ok(AutoOffConfig::parse(&ReadOnly(c).call(methods::GET_AUTO_OFF_CONFIG, Some(json!({"start_index": 0})))?))
    }

    pub fn presets(c: &dyn Caller) -> TResult<Vec<LightPreset>> {
        Ok(LightPreset::parse(&ReadOnly(c).call(methods::GET_PRESET_RULES, Some(json!({"start_index": 0})))?))
    }

    pub fn bulb_effects(c: &dyn Caller) -> TResult<Vec<BulbEffect>> {
        Ok(BulbEffect::parse(&ReadOnly(c).call(methods::GET_DYNAMIC_LIGHT_EFFECT_RULES, Some(json!({"start_index": 0})))?))
    }

    pub fn usage(c: &dyn Caller) -> TResult<DeviceUsage> {
        Ok(DeviceUsage::parse(&ReadOnly(c).call(methods::GET_DEVICE_USAGE, None)?))
    }

    pub fn latest_firmware(c: &dyn Caller) -> TResult<FirmwareInfo> {
        Ok(FirmwareInfo::parse(&ReadOnly(c).call(methods::GET_LATEST_FW, None)?))
    }

    pub fn download_state(c: &dyn Caller) -> TResult<DownloadState> {
        Ok(DownloadState::parse(&ReadOnly(c).call(methods::GET_FW_DOWNLOAD_STATE, None)?))
    }

    /// A camera's info, privacy mode and features (and saved positions when it can pan and tilt).
    pub fn camera(c: &dyn Caller, components: Option<Vec<String>>) -> TResult<super::camera::CameraStatus> {
        use super::camera as cam;
        let r = ReadOnly(c);
        let info = r.call(methods::CAM_GET_DEVICE_INFO, Some(cam::device_info_params()))?;
        let comps = match components {
            Some(c) => c,
            None => match r.call(methods::CAM_GET_COMPONENTS, Some(cam::components_params())) {
                Ok(v) => cam::parse_components(&v),
                Err(TapoError::DeviceError(..)) => vec![],
                Err(e) => return Err(e),
            },
        };
        let privacy = if comps.is_empty() || comps.iter().any(|c| c == cam::LENS_MASK) {
            match r.call(methods::CAM_GET_LENS_MASK, Some(cam::lens_mask_params())) {
                Ok(v) => cam::parse_lens_mask(&v),
                Err(TapoError::DeviceError(..)) => None,
                Err(e) => return Err(e),
            }
        } else {
            None
        };
        let presets = if comps.iter().any(|c| c == cam::PTZ) {
            match r.call(methods::CAM_GET_PRESETS, Some(cam::presets_params())) {
                Ok(v) => cam::parse_presets(&v),
                Err(TapoError::DeviceError(..)) => vec![],
                Err(e) => return Err(e),
            }
        } else {
            vec![]
        };
        let mut s = cam::parse_info(&info);
        s.privacy = privacy;
        s.components = comps;
        s.presets = presets;
        Ok(s)
    }
}

/// A decrypted reply: (error_code, result). Anything that isn't the expected JSON object is
/// [TapoError::Unreachable], never a crash.
pub fn parse_reply(plain: &[u8]) -> TResult<(i64, Value)> {
    let v: Value = serde_json::from_slice(plain).map_err(TapoError::unreachable)?;
    let o = v.as_object().ok_or_else(|| TapoError::unreachable("not an object"))?;
    let code = match o.get("error_code") {
        None => 0,
        Some(c) => c.as_i64().ok_or_else(|| TapoError::unreachable("error_code"))?,
    };
    Ok((code, o.get("result").cloned().unwrap_or(Value::Null)))
}

/// Milliseconds since 1970.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Records what was sent; answers every read with an empty object.
    pub struct Fake(pub Mutex<Vec<String>>);
    impl Caller for Fake {
        fn call(&self, method: &str, _: Option<Value>) -> TResult<Value> {
            self.0.lock().unwrap().push(method.to_string());
            Ok(json!({}))
        }
    }

    #[test]
    fn read_only_refuses_writes() {
        let f = Fake(Mutex::new(vec![]));
        for w in [methods::SET_DEVICE_INFO, methods::FW_DOWNLOAD, methods::SET_LED_INFO, methods::SET_AUTO_OFF_CONFIG, methods::CONTROL_CHILD, methods::SET_LIGHTING_EFFECT, methods::SET_DYNAMIC_LIGHT_EFFECT_RULE_ENABLE, methods::CAM_SET_LENS_MASK, methods::CAM_MOTOR_MOVE, methods::CAM_MOTOR_TO_PRESET, methods::CAM_REBOOT] {
            assert_eq!(ReadOnly(&f).call(w, None), Err(TapoError::WriteRefused(w.into())));
        }
        // Through a parent: only a child's own record, never a switch, also not next to it.
        for data in [json!({"method": "set_device_info", "params": {"device_on": true}}), json!({"method": methods::GET_TEMP_HUMIDITY_RECORDS, "params": {"device_on": true}}), json!({"method": methods::GET_TEMP_HUMIDITY_RECORDS, "extra": 1}), json!([])] {
            assert!(ReadOnly(&f).call(methods::CONTROL_CHILD, Some(json!({"device_id": "x", "requestData": data}))).is_err());
        }
        assert!(f.0.lock().unwrap().is_empty());
        let _ = climate::read(&f, "x", 0);
        assert_eq!(f.0.lock().unwrap().drain(..).collect::<Vec<_>>(), [methods::CONTROL_CHILD]);
        // Every read path sends only reads.
        let _ = reads::info(&f);
        let _ = reads::energy(&f);
        let _ = reads::components(&f);
        let _ = reads::children(&f);
        let _ = reads::led(&f);
        let _ = reads::auto_off(&f);
        let _ = reads::presets(&f);
        let _ = reads::bulb_effects(&f);
        let _ = reads::usage(&f);
        let _ = reads::latest_firmware(&f);
        let _ = reads::download_state(&f);
        let _ = reads::camera(&f, None);
        let _ = energy::read(&f, energy::Range::Year, chrono_now());
        assert!(f.0.lock().unwrap().iter().all(|m| methods::is_read(m)));
    }

    fn chrono_now() -> energy::DateTime {
        energy::DateTime { date: energy::Date::new(2026, 11, 13), hour: 14 }
    }

    #[test]
    fn replies() {
        assert_eq!(parse_reply(br#"{"error_code":0,"result":{"a":1}}"#).unwrap(), (0, json!({"a":1})));
        assert_eq!(parse_reply(br#"{"error_code":-1501}"#).unwrap().0, -1501);
        assert!(parse_reply(b"garbage").is_err());
        assert!(parse_reply(br#"{"error_code":"x"}"#).is_err());
    }
}

/// End to end against the simulated devices (tools/mock-tapo) on this computer's loopback:
/// `mock-tapo 18080 18443 20002 &` then `cargo test against_mock -- --ignored`.
#[cfg(test)]
mod mock_tests {
    use super::*;
    use std::sync::Arc;

    fn setup() {
        unsafe {
            std::env::set_var("TAPOCTRL_TEST_LOOPBACK", "1");
            std::env::set_var("TAPOCTRL_TEST_HTTP_PORT", "18080");
            std::env::set_var("TAPOCTRL_TEST_HTTPS_PORT", "18443");
            std::env::set_var("TAPOCTRL_TEST_UDP_PORT", "20002");
        }
    }

    fn parts() -> passthrough::AccountParts {
        passthrough::AccountParts { saved: true, legacy: Some(crypto::LegacySecret::of("alex@example.com", "Example-Pass-1", false)), camera: Some(crypto::CameraSecret::of("Example-Pass-1")) }
    }

    fn smart(n: u8) -> passthrough::SmartClient {
        passthrough::SmartClient::new(std::net::Ipv4Addr::new(127, 0, 0, n), Arc::new(|| crypto::auth_hashes("alex@example.com", "Example-Pass-1")), Arc::new(parts), Arc::new(|| None), Arc::new(|| Some(2)))
    }

    #[test]
    #[ignore]
    fn against_mock() {
        setup();
        let plug = smart(2);
        let info = reads::info(&plug).unwrap();
        assert_eq!(info.nickname, "Kitchen kettle");
        assert_eq!(plug.protocol(), Some("klap"));
        plug.call(methods::SET_DEVICE_INFO, Some(json!({"device_on": false}))).unwrap();
        assert_eq!(reads::info(&plug).unwrap().on, Some(false));
        assert!(reads::energy(&plug).unwrap().today_wh.is_some());
        let s = energy::read(&plug, energy::Range::Year, energy::DateTime { date: energy::Date::new(2026, 12, 14), hour: 10 }).unwrap();
        assert_eq!(s.bars.len(), 12);
        let strip = smart(5);
        assert_eq!(reads::children(&strip).unwrap().len(), 3);
        let hub = smart(6);
        assert_eq!(reads::children(&hub).unwrap().len(), 4);
        let old = smart(8);
        assert_eq!(reads::info(&old).unwrap().model, "P100");
        assert_eq!(old.protocol(), Some("passthrough"));
        let other = smart(11);
        assert_eq!(reads::info(&other), Err(TapoError::WrongAccount));
        // Cameras: certificate, then both logins.
        let der = crate::net::http::fetch_leaf(std::net::Ipv4Addr::new(127, 0, 0, 9), 3000).unwrap();
        let pin = crate::net::http::fingerprint(&der);
        let p2 = pin.clone();
        let cam = camera::CameraClient::new(std::net::Ipv4Addr::new(127, 0, 0, 9), Arc::new(move || Some(p2.clone())), Arc::new(parts));
        let st = reads::camera(&cam, None).unwrap();
        assert_eq!(st.model, "C200");
        assert!(st.can_pan_tilt() && st.presets.len() == 2);
        cam.call(methods::CAM_SET_LENS_MASK, Some(camera::set_lens_mask_params(true))).unwrap();
        assert_eq!(reads::camera(&cam, None).unwrap().privacy, Some(true));
        let p3 = pin.clone();
        let cam2 = camera::CameraClient::new(std::net::Ipv4Addr::new(127, 0, 0, 10), Arc::new(move || Some(p3.clone())), Arc::new(parts));
        assert_eq!(reads::camera(&cam2, None).unwrap().model, "C110");
        let wrong = camera::CameraClient::new(std::net::Ipv4Addr::new(127, 0, 0, 10), Arc::new(|| Some("00:11".into())), Arc::new(parts));
        assert_eq!(reads::camera(&wrong, None), Err(TapoError::CertificateChanged));
        // A refused password: held back, so an account that fits now isn't tried by itself, only after a tap.
        let fits = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let f2 = fits.clone();
        let p4 = pin.clone();
        let source = move || {
            let mut p = parts();
            if !f2.load(std::sync::atomic::Ordering::SeqCst) {
                p.camera = Some(crypto::CameraSecret::of("not the password"));
                p.legacy = None;
            }
            p
        };
        let cam3 = camera::CameraClient::new(std::net::Ipv4Addr::new(127, 0, 0, 9), Arc::new(move || Some(p4.clone())), Arc::new(source));
        assert_eq!(reads::camera(&cam3, None), Err(TapoError::WrongAccount));
        fits.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(reads::camera(&cam3, None), Err(TapoError::WrongAccount));
        cam3.ask_again();
        assert_eq!(reads::camera(&cam3, None).unwrap().model, "C200");
        // Discovery over loopback, range scan.
        let found = discovery::scan((2..=11).map(|n| std::net::Ipv4Addr::new(127, 0, 0, n)).collect(), None, discovery::WIFI, Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(|_, _| {}), Arc::new(|_| {}));
        assert_eq!(found.len(), 10, "{found:?}");
        assert!(found.iter().any(|f| f.camera()));
        // Firmware: check, install (only fw_download without parameters), progress, restart, new version.
        assert!(reads::latest_firmware(&plug).unwrap().need_upgrade);
        plug.call(methods::FW_DOWNLOAD, None).unwrap();
        let mut seen = vec![];
        for _ in 0..10 {
            match reads::download_state(&plug) {
                Ok(d) => seen.push(d.progress.unwrap_or(-1)),
                Err(_) => break,
            }
        }
        assert!(seen.contains(&100), "{seen:?}");
        let mut back = None;
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            plug.reset();
            if let Ok(i) = reads::info(&plug) {
                back = Some(i);
                break;
            }
        }
        assert_eq!(back.unwrap().fw_version.as_deref(), Some("1.3.0 Build 241201 Rel.54321"));
    }
}
