// SPDX-License-Identifier: GPL-3.0-only
//! What devices tell (DeviceInfo.kt, Features.kt): lenient parsing, missing or odd fields stay None.
//! Field names as python-kasa and the tapo crate read them. Nothing here sends anything.

use base64::Engine;
use serde_json::{Map, Value};

use super::TapoError;

fn obj(v: &Value) -> &Map<String, Value> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    v.as_object().unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

pub fn s(o: &Map<String, Value>, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(str::to_string)
}

pub fn i(o: &Map<String, Value>, k: &str) -> Option<i64> {
    let v = o.get(k)?;
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

pub fn d(o: &Map<String, Value>, k: &str) -> Option<f64> {
    let v = o.get(k)?;
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

pub fn b(o: &Map<String, Value>, k: &str) -> Option<bool> {
    match o.get(k)? {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s == "true" => Some(true),
        Value::String(s) if s == "false" => Some(false),
        _ => None,
    }
}

/// Tapo sends names and the Wi-Fi name as Base64; plain text is kept as it is.
pub fn b64_text(s: &str) -> String {
    match base64::engine::general_purpose::STANDARD.decode(s) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(t) if !t.chars().any(|c| c < ' ' || c == '\u{fffd}') => t,
            _ => s.to_string(),
        },
        Err(_) => s.to_string(),
    }
}

pub fn to_b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s.as_bytes())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Plug,
    Bulb,
    Strip,
    Switch,
    Dimmer,
    Hub,
    Camera,
    Other,
}

/// What a plug does after a power cut (read-only in TapoCtrl).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerCut {
    LastState,
    AlwaysOn,
    AlwaysOff,
}

/// Which effect a light is showing.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectState {
    pub enabled: bool,
    pub name: Option<String>,
    pub id: Option<String>,
}

/// What get_device_info tells about a device.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DeviceInfo {
    pub device_id: Option<String>,
    pub model: String,
    pub kind_type: String,
    pub nickname: String,
    pub fw_version: Option<String>,
    pub hw_version: Option<String>,
    pub mac: Option<String>,
    pub ip: Option<String>,
    pub ssid: Option<String>,
    pub rssi: Option<i64>,
    pub signal_level: Option<i64>,
    pub on: Option<bool>,
    pub brightness: Option<i64>,
    pub color_temp: Option<i64>,
    pub color_temp_range: (i64, i64),
    pub hue: Option<i64>,
    pub saturation: Option<i64>,
    pub overheated: bool,
    pub on_time_seconds: Option<i64>,
    pub power_cut: Option<PowerCut>,
    pub effect: Option<EffectState>,
}

impl DeviceInfo {
    pub fn parse(r: &Value) -> Self {
        let o = obj(r);
        let range: Option<Vec<i64>> = o.get("color_temp_range").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).collect());
        DeviceInfo {
            device_id: s(o, "device_id"),
            model: s(o, "model").unwrap_or_default(),
            kind_type: s(o, "type").or_else(|| s(o, "device_type")).unwrap_or_default(),
            nickname: s(o, "nickname").map(|n| b64_text(&n)).unwrap_or_default(),
            fw_version: s(o, "fw_ver"),
            hw_version: s(o, "hw_ver"),
            mac: s(o, "mac"),
            ip: s(o, "ip"),
            ssid: s(o, "ssid").map(|n| b64_text(&n)),
            rssi: i(o, "rssi"),
            signal_level: i(o, "signal_level"),
            on: b(o, "device_on"),
            brightness: i(o, "brightness"),
            color_temp: i(o, "color_temp"),
            color_temp_range: match range {
                Some(r) if r.len() == 2 && r[0] < r[1] => (r[0], r[1]),
                _ => (2500, 6500),
            },
            hue: i(o, "hue"),
            saturation: i(o, "saturation"),
            overheated: b(o, "overheated") == Some(true) || s(o, "overheat_status").is_some_and(|x| x != "normal"),
            on_time_seconds: i(o, "on_time"),
            power_cut: parse_power_cut(o),
            effect: parse_effect(o),
        }
    }
    fn has(&self, word: &str) -> bool {
        self.kind_type.to_uppercase().contains(word)
    }
    pub fn is_light(&self) -> bool {
        self.has("BULB") || self.has("LIGHT")
    }
    pub fn is_plug(&self) -> bool {
        self.has("PLUG")
    }
    pub fn is_switch(&self) -> bool {
        self.has("SWITCH")
    }
    pub fn is_hub(&self) -> bool {
        self.has("HUB")
    }
    pub fn has_brightness(&self) -> bool {
        self.brightness.is_some()
    }
    pub fn has_color_temp(&self) -> bool {
        self.color_temp.is_some() && self.color_temp_range.0 < self.color_temp_range.1
    }
    pub fn has_color(&self) -> bool {
        self.hue.is_some() && self.saturation.is_some()
    }
    pub fn kind(&self) -> DeviceKind {
        if self.is_plug() {
            DeviceKind::Plug
        } else if self.is_hub() {
            DeviceKind::Hub
        } else if self.is_switch() {
            if self.brightness.is_some() { DeviceKind::Dimmer } else { DeviceKind::Switch }
        } else if self.is_light() && self.model.to_uppercase().starts_with("L9") {
            DeviceKind::Strip
        } else if self.is_light() {
            DeviceKind::Bulb
        } else {
            DeviceKind::Other
        }
    }
}

fn parse_power_cut(o: &Map<String, Value>) -> Option<PowerCut> {
    let d = o.get("default_states")?.as_object()?;
    match s(d, "type").as_deref() {
        Some("last_states") => Some(PowerCut::LastState),
        Some("custom") => match d.get("state").and_then(Value::as_object).and_then(|st| b(st, "on")) {
            Some(true) => Some(PowerCut::AlwaysOn),
            Some(false) => Some(PowerCut::AlwaysOff),
            None => None,
        },
        _ => None,
    }
}

/// A light strip's `lighting_effect`, or a colour bulb's `dynamic_light_effect_enable` and `_id`.
fn parse_effect(o: &Map<String, Value>) -> Option<EffectState> {
    if let Some(e) = o.get("lighting_effect").and_then(Value::as_object) {
        return Some(EffectState { enabled: i(e, "enable").unwrap_or(0) != 0 || b(e, "enable") == Some(true), name: s(e, "name"), id: s(e, "id") });
    }
    let dynamic = b(o, "dynamic_light_effect_enable")?;
    Some(EffectState { enabled: dynamic, name: None, id: s(o, "dynamic_light_effect_id") })
}

/// get_energy_usage: today's and this month's energy in Wh, and the power now in W.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EnergyUsage {
    pub today_wh: Option<f64>,
    pub month_wh: Option<f64>,
    pub power_w: Option<f64>,
    pub today_minutes: Option<i64>,
    pub month_minutes: Option<i64>,
}

impl EnergyUsage {
    pub fn parse(r: &Value) -> Self {
        let o = obj(r);
        EnergyUsage {
            today_wh: d(o, "today_energy"),
            month_wh: d(o, "month_energy"),
            // Here current_power is in milliwatts; get_current_power reports watts.
            power_w: d(o, "current_power").map(|x| x / 1000.0),
            today_minutes: i(o, "today_runtime"),
            month_minutes: i(o, "month_runtime"),
        }
    }
    pub fn parse_power_w(r: &Value) -> Option<f64> {
        d(obj(r), "current_power")
    }
}

/// get_latest_fw.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareInfo {
    pub need_upgrade: bool,
    pub version: Option<String>,
    pub release_date: Option<String>,
    pub notes: Option<String>,
}

impl FirmwareInfo {
    pub fn parse(r: &Value) -> Self {
        let o = obj(r);
        let nb = |k: &str| s(o, k).filter(|x| !x.trim().is_empty());
        FirmwareInfo { need_upgrade: b(o, "need_to_upgrade") == Some(true), version: nb("fw_ver"), release_date: nb("release_date"), notes: nb("release_note") }
    }
}

/// get_fw_download_state.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadState {
    pub status: Option<i64>,
    pub progress: Option<i64>,
}

impl DownloadState {
    pub fn parse(r: &Value) -> Self {
        let o = obj(r);
        DownloadState { status: i(o, "status"), progress: i(o, "download_progress") }
    }
}

/// component_nego: `{"component_list":[{"id":"led","ver_code":1}, …]}`.
pub fn parse_components(r: &Value) -> Vec<String> {
    obj(r).get("component_list").and_then(Value::as_array).map(|a| a.iter().filter_map(|c| c.as_object().and_then(|c| s(c, "id"))).collect()).unwrap_or_default()
}

pub mod components {
    pub const CHILD_DEVICE: &str = "child_device";
    pub const LED: &str = "led";
    pub const AUTO_OFF: &str = "auto_off";
    pub const DEVICE_USAGE: &str = "device_usage";
    pub const STRIP_EFFECT: &str = "light_strip_lighting_effect";
    pub const BULB_EFFECT: &str = "light_effect";
    pub const PRESET: &str = "preset";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildKind {
    Socket,
    Switch,
    Temperature,
    Contact,
    Motion,
    Button,
    Other,
}

/// One child: a power-strip socket, or a sensor or switch paired with a hub.
#[derive(Clone, Debug, PartialEq)]
pub struct ChildInfo {
    pub device_id: String,
    pub nickname: String,
    pub model: String,
    pub category: String,
    pub position: Option<i64>,
    pub on: Option<bool>,
    pub brightness: Option<i64>,
    pub online: Option<bool>,
    pub low_battery: Option<bool>,
    pub temperature: Option<f64>,
    pub fahrenheit: bool,
    pub humidity: Option<i64>,
    pub open: Option<bool>,
    pub detected: Option<bool>,
}

const MAX_CHILDREN: usize = 64;

impl ChildInfo {
    pub fn kind(&self) -> ChildKind {
        let cat = self.category.to_lowercase();
        if self.temperature.is_some() || self.humidity.is_some() {
            ChildKind::Temperature
        } else if self.open.is_some() {
            ChildKind::Contact
        } else if self.detected.is_some() {
            ChildKind::Motion
        } else if cat.contains("plug") {
            ChildKind::Socket
        } else if self.on.is_some() && (cat.contains("switch") || self.model.to_uppercase().starts_with('S')) {
            ChildKind::Switch
        } else if self.on.is_some() {
            ChildKind::Socket
        } else if self.model.to_uppercase().starts_with("S200") || cat.contains("button") {
            ChildKind::Button
        } else {
            ChildKind::Other
        }
    }

    /// Whether it can be switched (a socket or a wall switch); sensors are read-only.
    pub fn switchable(&self) -> bool {
        self.on.is_some() && matches!(self.kind(), ChildKind::Socket | ChildKind::Switch)
    }

    pub fn parse(o: &Map<String, Value>) -> Option<Self> {
        let id = s(o, "device_id")?;
        let unit = s(o, "temp_unit").or_else(|| s(o, "temperature_unit"));
        Some(ChildInfo {
            device_id: id,
            nickname: s(o, "nickname").map(|n| b64_text(&n)).unwrap_or_default(),
            model: s(o, "model").unwrap_or_default(),
            category: s(o, "category").unwrap_or_default(),
            position: i(o, "position"),
            on: b(o, "device_on"),
            brightness: i(o, "brightness"),
            online: s(o, "status").map(|x| x.eq_ignore_ascii_case("online")),
            low_battery: b(o, "at_low_battery"),
            temperature: d(o, "current_temp").or_else(|| d(o, "current_temperature")),
            fahrenheit: unit.is_some_and(|u| u.to_lowercase().starts_with('f')),
            humidity: i(o, "current_humidity"),
            open: b(o, "open"),
            detected: b(o, "detected"),
        })
    }

    /// One page of get_child_device_list: the children and the "sum" the device reports.
    pub fn parse_page(r: &Value) -> (Vec<ChildInfo>, usize) {
        let o = obj(r);
        let list: Vec<ChildInfo> = o.get("child_device_list").and_then(Value::as_array).map(|a| a.iter().filter_map(|c| c.as_object().and_then(ChildInfo::parse)).collect()).unwrap_or_default();
        let sum = i(o, "sum").map(|x| x.clamp(0, MAX_CHILDREN as i64) as usize).unwrap_or(list.len().min(MAX_CHILDREN));
        (list.into_iter().take(MAX_CHILDREN).collect(), sum)
    }
}

/// The status light: `led_rule` is "always", "never" or "night_mode". `raw` is sent back whole.
#[derive(Clone, Debug, PartialEq)]
pub struct LedInfo {
    pub rule: Option<String>,
    pub raw: Map<String, Value>,
}

impl LedInfo {
    pub fn on(&self) -> Option<bool> {
        self.rule.as_ref().map(|r| r != "never")
    }
    pub fn parse(r: &Value) -> Self {
        let o = obj(r);
        LedInfo { rule: s(o, "led_rule"), raw: o.clone() }
    }
}

/// Auto-off: whether it's on and after how many minutes.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoOffConfig {
    pub enabled: bool,
    pub delay_min: i64,
}

impl AutoOffConfig {
    pub fn parse(r: &Value) -> Self {
        let o = obj(r);
        AutoOffConfig { enabled: b(o, "enable") == Some(true), delay_min: i(o, "delay_min").unwrap_or(120).clamp(1, 24 * 60) }
    }
}

/// get_device_usage: minutes on today, in the last 7 and 30 days.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceUsage {
    pub today: Option<i64>,
    pub past7: Option<i64>,
    pub past30: Option<i64>,
}

impl DeviceUsage {
    pub fn parse(r: &Value) -> Self {
        let t = obj(r).get("time_usage").map(obj).cloned().unwrap_or_default();
        DeviceUsage { today: i(&t, "today"), past7: i(&t, "past7"), past30: i(&t, "past30") }
    }
}

/// The reply to control_child: `{"responseData":{"error_code":0,…}}`. A non-zero code is an error.
pub fn check_child_reply(r: &Value) -> Result<(), TapoError> {
    let Some(data) = obj(r).get("responseData").and_then(Value::as_object) else { return Ok(()) };
    let code = i(data, "error_code").unwrap_or(0);
    if code != 0 { Err(TapoError::DeviceError(code, None)) } else { Ok(()) }
}

/// One light preset saved on the device.
#[derive(Clone, Debug, PartialEq)]
pub struct LightPreset {
    pub brightness: i64,
    pub color_temp: Option<i64>,
    pub hue: Option<i64>,
    pub saturation: Option<i64>,
}

impl LightPreset {
    /// `{"states":[{"brightness":50,"color_temp":2700,…}]}`, or on brightness-only bulbs
    /// `{"brightness":[10,30,50,…]}`. States that hold an effect instead of a brightness are skipped.
    pub fn parse(r: &Value) -> Vec<Self> {
        let o = obj(r);
        if let Some(list) = o.get("states").and_then(Value::as_array) {
            return list
                .iter()
                .filter_map(|e| {
                    let st = e.as_object()?;
                    let br = i(st, "brightness")?;
                    Some(LightPreset { brightness: br.clamp(1, 100), color_temp: i(st, "color_temp").filter(|t| *t > 0), hue: i(st, "hue"), saturation: i(st, "saturation") })
                })
                .take(16)
                .collect();
        }
        o.get("brightness").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).map(|v| LightPreset { brightness: v.clamp(1, 100), color_temp: None, hue: None, saturation: None }).take(16).collect()).unwrap_or_default()
    }
}

/// A colour bulb's built-in effect (L1 "Party", L2 "Relax"). `default_name` when the bulb has no name
/// of its own for it, so the screen shows the translated built-in name.
#[derive(Clone, Debug, PartialEq)]
pub struct BulbEffect {
    pub id: String,
    pub name: String,
    pub default_name: bool,
}

impl BulbEffect {
    pub fn parse(r: &Value) -> Vec<Self> {
        obj(r)
            .get("rule_list")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let o = e.as_object()?;
                        let id = s(o, "id")?;
                        let own = s(o, "scene_name").filter(|n| !n.trim().is_empty()).map(|n| b64_text(&n));
                        let default = match id.as_str() {
                            "L1" => Some("Party"),
                            "L2" => Some("Relax"),
                            _ => None,
                        };
                        Some(BulbEffect { name: own.clone().or(default.map(str::to_string)).unwrap_or_else(|| id.clone()), default_name: own.is_none() && default.is_some(), id })
                    })
                    .take(16)
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// The 17 built-in light strip effects, exactly as python-kasa sends them with set_lighting_effect.
pub fn strip_effects() -> Vec<Value> {
    serde_json::from_str::<Value>(include_str!("../../data/strip_effects.json")).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().into_iter().filter(|e| e.get("name").and_then(Value::as_str).is_some()).collect()
}

pub fn effect_name(e: &Value) -> String {
    e.get("name").and_then(Value::as_str).unwrap_or("").to_string()
}

/// `effect` switched on with `brightness` (1-100), or off: the same definition with enable 0.
pub fn strip_effect_request(effect: &Value, on: bool, brightness: Option<i64>) -> Value {
    let mut m = effect.as_object().cloned().unwrap_or_default();
    m.insert("enable".into(), Value::from(if on { 1 } else { 0 }));
    if let Some(b) = brightness {
        m.insert("brightness".into(), Value::from(b.clamp(1, 100)));
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn device_info() {
        let r = json!({"device_id":"x","model":"L530","type":"SMART.TAPOBULB","nickname": to_b64("Desk lamp"),
            "fw_ver":"1.1.0 Build 230101","hw_ver":"2.0","mac":"AA-BB","rssi":-50,"signal_level":3,"device_on":true,
            "brightness":40,"color_temp":2700,"hue":120,"saturation":80,"color_temp_range":[2500,6500]});
        let i = DeviceInfo::parse(&r);
        assert_eq!(i.nickname, "Desk lamp");
        assert!(i.is_light() && i.has_brightness() && i.has_color_temp() && i.has_color());
        assert_eq!(i.kind(), DeviceKind::Bulb);
        let e = EnergyUsage::parse(&json!({"today_energy":120,"month_energy":4500,"current_power":15300}));
        assert!((e.power_w.unwrap() - 15.3).abs() < 1e-9);
        assert_eq!(b64_text("plain name!"), "plain name!");
    }

    #[test]
    fn features() {
        let (kids, sum) = ChildInfo::parse_page(&json!({"child_device_list":[
            {"device_id":"a","category":"plug.powerstrip.sub-plug","device_on":true,"position":1},
            {"device_id":"b","model":"T310","current_temp":21.5,"current_humidity":40,"temp_unit":"celsius"},
            {"device_id":"c","model":"T110","open":true,"at_low_battery":true},
            {"device_id":"d","model":"T100","detected":false,"status":"offline"},
            {"device_id":"e","model":"S200B"}], "sum": 5}));
        assert_eq!(sum, 5);
        let k: Vec<ChildKind> = kids.iter().map(|c| c.kind()).collect();
        assert_eq!(k, vec![ChildKind::Socket, ChildKind::Temperature, ChildKind::Contact, ChildKind::Motion, ChildKind::Button]);
        assert!(kids[0].switchable() && !kids[1].switchable());
        assert_eq!(kids[3].online, Some(false));
        assert_eq!(LedInfo::parse(&json!({"led_rule":"never"})).on(), Some(false));
        assert_eq!(AutoOffConfig::parse(&json!({"enable":true,"delay_min":0})).delay_min, 1);
        assert!(check_child_reply(&json!({"responseData":{"error_code":-1}})).is_err());
        let p = LightPreset::parse(&json!({"brightness":[10,50]}));
        assert_eq!(p.len(), 2);
        let e = BulbEffect::parse(&json!({"rule_list":[{"id":"L1","scene_name":""},{"id":"L2","scene_name": to_b64("Calm")}]}));
        assert!(e[0].default_name && e[0].name == "Party" && !e[1].default_name && e[1].name == "Calm");
        assert_eq!(strip_effects().len(), 17);
        let pc = DeviceInfo::parse(&json!({"default_states":{"type":"custom","state":{"on":true}}}));
        assert_eq!(pc.power_cut, Some(PowerCut::AlwaysOn));
    }
}
