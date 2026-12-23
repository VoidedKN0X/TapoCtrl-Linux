// SPDX-License-Identifier: GPL-3.0-only
//! Simulated Tapo devices for testing TapoCtrl without touching any real device: plugs, bulbs, a light
//! strip, a power strip, a hub with sensors, a dimmer, an older-firmware plug (securePassthrough) and two
//! cameras (TPAP and encrypt_type 3), each on its own loopback address 127.0.0.x. Runs only on 127.0.0.x.
//!
//!   mock-tapo [http_port=8080] [https_port=8443] [udp_port=20002]
//!   then run TapoCtrl with TAPOCTRL_TEST_LOOPBACK=1 TAPOCTRL_TEST_HTTP_PORT=8080 …
//!
//! The account of every simulated device (except the "other account" plug) is alex@example.com with the
//! password Example-Pass-1. Uses TapoCtrl's own protocol code (src/tapo/crypto.rs) for the server side.

#[path = "../../../src/tapo/crypto.rs"]
#[allow(dead_code)]
mod crypto;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openssl::bn::BigNum;
use openssl::pkey::PKey;
use openssl::rsa::{Padding, Rsa};
use openssl::ssl::{SslAcceptor, SslMethod};
use serde_json::{Value, json};

const EMAIL: &str = "alex@example.com";
const PASSWORD: &str = "Example-Pass-1";

fn b64s(s: &str) -> String {
    crypto::b64(s.as_bytes())
}

#[derive(Clone, Copy, PartialEq)]
enum Proto {
    Klap,
    Passthrough,
    CamTpap,
    CamSecure,
}

struct Device {
    proto: Proto,
    email: String,
    info: Value,
    components: Vec<&'static str>,
    children: Vec<Value>,
    led: Value,
    auto_off: Value,
    // firmware
    fw_progress: i64,
    fw_running: bool,
    rebooting_until: Option<Instant>,
    // sessions: cookie/stok -> state
    klap: HashMap<String, KlapS>,
    pt: HashMap<String, PtS>,
    tpap_pending: Option<TpapPending>,
    tpap: HashMap<String, crypto::TpapSession>,
    secure: HashMap<String, crypto::CameraAesSession>,
    secure_nonce: Option<(String, String)>,
    cam: Value,
}

struct KlapS {
    local: Vec<u8>,
    remote: Vec<u8>,
    session: Option<crypto::KlapSession>,
}

struct PtS {
    key: [u8; 16],
    iv: [u8; 16],
    token: Option<String>,
}

struct TpapPending {
    w0: BigNum,
    l: openssl::ec::EcPoint,
    y: BigNum,
    yb: Vec<u8>,
    user_random: Vec<u8>,
    dev_random: Vec<u8>,
}

type Devices = Arc<Mutex<HashMap<Ipv4Addr, Device>>>;

fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn local_time() -> String {
    let t = now_s() as i64;
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    // civil from days
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

fn base_info(model: &str, ty: &str, name: &str, mac: &str) -> Value {
    json!({
        "device_id": format!("80{}", mac.replace('-', "")), "model": model, "type": ty, "nickname": b64s(name),
        "fw_ver": "1.2.3 Build 240101 Rel.12345", "hw_ver": "1.0", "mac": mac, "ip": "192.0.2.10",
        "ssid": b64s("Example Wi-Fi"), "rssi": -48, "signal_level": 3, "device_on": true, "on_time": 3600, "overheated": false,
    })
}

fn device(proto: Proto, info: Value, components: Vec<&'static str>) -> Device {
    Device {
        proto,
        email: EMAIL.into(),
        info,
        components,
        children: vec![],
        led: json!({"led_rule": "always", "led_status": true, "night_mode": {"night_mode_type": "sunrise_sunset", "sunrise_offset": 0, "sunset_offset": 0, "start_time": 0, "end_time": 0}}),
        auto_off: json!({"enable": false, "delay_min": 120}),
        fw_progress: 0,
        fw_running: false,
        rebooting_until: None,
        klap: HashMap::new(),
        pt: HashMap::new(),
        tpap_pending: None,
        tpap: HashMap::new(),
        secure: HashMap::new(),
        secure_nonce: None,
        cam: json!({"privacy": false}),
    }
}

fn make_devices() -> HashMap<Ipv4Addr, Device> {
    let mut m = HashMap::new();
    let ip = |n: u8| Ipv4Addr::new(127, 0, 0, n);
    let mut plug = base_info("P110", "SMART.TAPOPLUG", "Kitchen kettle", "AA-BB-CC-00-00-02");
    plug["default_states"] = json!({"type": "last_states", "state": {}});
    m.insert(ip(2), device(Proto::Klap, plug, vec!["device", "energy_monitoring", "led", "auto_off", "device_usage", "firmware", "default_states"]));
    let mut bulb = base_info("L530", "SMART.TAPOBULB", "Desk lamp", "AA-BB-CC-00-00-03");
    for (k, v) in [("brightness", json!(60)), ("color_temp", json!(2700)), ("hue", json!(30)), ("saturation", json!(80)), ("color_temp_range", json!([2500, 6500])), ("dynamic_light_effect_enable", json!(false))] {
        bulb[k] = v;
    }
    m.insert(ip(3), device(Proto::Klap, bulb, vec!["device", "brightness", "color", "color_temperature", "preset", "light_effect", "device_usage", "firmware"]));
    let mut strip = base_info("L900-5", "SMART.TAPOBULB", "TV backlight", "AA-BB-CC-00-00-04");
    for (k, v) in [("brightness", json!(80)), ("color_temp", json!(0)), ("hue", json!(200)), ("saturation", json!(90)), ("lighting_effect", json!({"enable": 0, "name": "Aurora", "id": "TapoStrip_1MClvV18i15Jq3bvJVf0eP"}))] {
        strip[k] = v;
    }
    m.insert(ip(4), device(Proto::Klap, strip, vec!["device", "brightness", "color", "light_strip_lighting_effect", "preset", "firmware"]));
    let mut ps = device(Proto::Klap, base_info("P300", "SMART.TAPOPLUG", "Office strip", "AA-BB-CC-00-00-05"), vec!["device", "child_device", "led", "firmware"]);
    ps.info.as_object_mut().unwrap().remove("device_on");
    for i in 1..=3 {
        ps.children.push(json!({"device_id": format!("socket{i}"), "nickname": if i == 2 { b64s("Monitor") } else { String::new() }, "category": "plug.powerstrip.sub-plug", "position": i, "device_on": i != 3, "model": "P300"}));
    }
    m.insert(ip(5), ps);
    let mut hub = device(Proto::Klap, base_info("H100", "SMART.TAPOHUB", "Hall hub", "AA-BB-CC-00-00-06"), vec!["device", "child_device", "firmware"]);
    hub.info.as_object_mut().unwrap().remove("device_on");
    hub.children = vec![
        json!({"device_id": "t310", "model": "T310", "nickname": b64s("Bedroom climate"), "category": "subg.trigger.temp-hmdt-sensor", "current_temp": 21.4, "current_humidity": 48, "temp_unit": "celsius", "status": "online", "at_low_battery": false}),
        json!({"device_id": "t110", "model": "T110", "nickname": b64s("Front door"), "category": "subg.trigger.contact-sensor", "open": false, "status": "online", "at_low_battery": true}),
        json!({"device_id": "t100", "model": "T100", "nickname": b64s("Hallway motion"), "category": "subg.trigger.motion-sensor", "detected": true, "status": "online"}),
        json!({"device_id": "s200", "model": "S200B", "nickname": b64s("Bedside button"), "category": "subg.trigger.button", "status": "offline"}),
    ];
    m.insert(ip(6), hub);
    let mut dim = base_info("S500D", "SMART.TAPOSWITCH", "Living room dimmer", "AA-BB-CC-00-00-07");
    dim["brightness"] = json!(45);
    m.insert(ip(7), device(Proto::Klap, dim, vec!["device", "brightness", "led", "firmware"]));
    m.insert(ip(8), device(Proto::Passthrough, base_info("P100", "SMART.TAPOPLUG", "Old plug", "AA-BB-CC-00-00-08"), vec!["device", "firmware"]));
    let mut cam = device(Proto::CamTpap, json!({}), vec![]);
    cam.cam = json!({"privacy": false, "model": "C200", "name": "Garden camera", "mac": "AA-BB-CC-00-00-09"});
    m.insert(ip(9), cam);
    let mut cam2 = device(Proto::CamSecure, json!({}), vec![]);
    cam2.cam = json!({"privacy": true, "model": "C110", "name": "Shed camera", "mac": "AA-BB-CC-00-00-10", "noptz": true});
    m.insert(ip(10), cam2);
    let mut other = device(Proto::Klap, base_info("P110", "SMART.TAPOPLUG", "Neighbour plug", "AA-BB-CC-00-00-11"), vec!["device"]);
    other.email = "someone.else@example.com".into();
    m.insert(ip(11), other);
    m
}

// ---------------------------------------------------------------- HTTP

struct Req {
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_req(s: &mut impl Read) -> Option<Req> {
    let mut buf = vec![];
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let mut lines = head.split("\r\n");
    let path = lines.next()?.split_whitespace().nth(1)?.to_string();
    let mut headers = HashMap::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = buf[end + 4..].to_vec();
    while body.len() < len {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Some(Req { path, headers, body })
}

fn respond(s: &mut impl Write, code: u16, body: &[u8], cookie: Option<&str>) {
    let mut h = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    if let Some(c) = cookie {
        h.push_str(&format!("Set-Cookie: {c}\r\n"));
    }
    h.push_str("\r\n");
    let _ = s.write_all(h.as_bytes());
    let _ = s.write_all(body);
    let _ = s.flush();
}

fn cookie_of(r: &Req) -> String {
    r.headers.get("cookie").and_then(|c| c.split(';').find_map(|p| p.trim().strip_prefix("TP_SESSIONID=").map(str::to_string))).unwrap_or_default()
}

// ---------------------------------------------------------------- the device's own methods

fn energy_data(params: &Value) -> Value {
    let interval = params.get("interval").and_then(Value::as_i64).unwrap_or(60);
    let start = params.get("start_timestamp").and_then(Value::as_i64).unwrap_or(0);
    let now = now_s() as i64 + 86400;
    let n = match interval {
        60 => ((params.get("end_timestamp").and_then(Value::as_i64).unwrap_or(start) - start) / 3600 + 24).clamp(0, 24 * 8),
        1440 => ((now - start) / 86400 + 1).clamp(0, 92),
        _ => 12,
    };
    let data: Vec<i64> = (0..n).map(|i| match interval {
        60 => [8, 6, 5, 5, 6, 9, 30, 85, 60, 40, 35, 42, 55, 48, 30, 28, 33, 70, 120, 95, 80, 60, 30, 15][(i % 24) as usize],
        1440 => 300 + (i * 37 % 220),
        _ => {
            if start + i * 31 * 86400 > now { 0 } else { 9000 + (i * 1300 % 6000) }
        }
    }).collect();
    json!({"local_time": local_time(), "data": data, "start_timestamp": start, "end_timestamp": params.get("end_timestamp"), "interval": interval})
}

fn method(d: &mut Device, m: &str, p: &Value) -> Result<Value, i64> {
    let info = &mut d.info;
    match m {
        "get_device_info" => Ok(info.clone()),
        "component_nego" => Ok(json!({"component_list": d.components.iter().map(|c| json!({"id": c, "ver_code": 1})).collect::<Vec<_>>()})),
        "set_device_info" => {
            if let Some(o) = p.as_object() {
                for (k, v) in o {
                    info[k] = v.clone();
                }
                if o.contains_key("hue") {
                    info["dynamic_light_effect_enable"] = json!(false);
                    if info.get("lighting_effect").is_some() {
                        info["lighting_effect"]["enable"] = json!(0);
                    }
                }
            }
            Ok(json!({}))
        }
        "get_energy_usage" if d.components.contains(&"energy_monitoring") => Ok(json!({"today_runtime": 425, "month_runtime": 9120, "today_energy": 812, "month_energy": 14250, "current_power": if info["device_on"] == json!(true) { 1843200 } else { 0 }, "local_time": local_time()})),
        "get_current_power" if d.components.contains(&"energy_monitoring") => Ok(json!({"current_power": if info["device_on"] == json!(true) { 1843 } else { 0 }})),
        "get_energy_data" if d.components.contains(&"energy_monitoring") => Ok(energy_data(p)),
        "get_led_info" => Ok(d.led.clone()),
        "set_led_info" => {
            d.led = p.clone();
            Ok(json!({}))
        }
        "get_auto_off_config" => Ok(d.auto_off.clone()),
        "set_auto_off_config" => {
            d.auto_off = p.clone();
            Ok(json!({}))
        }
        "get_device_usage" => Ok(json!({"time_usage": {"today": 425, "past7": 2880, "past30": 11400}, "power_usage": {}})),
        "get_preset_rules" => Ok(json!({"states": [{"brightness": 50, "color_temp": 2700, "hue": 0, "saturation": 0}, {"brightness": 100, "color_temp": 0, "hue": 240, "saturation": 100}, {"brightness": 20, "color_temp": 0, "hue": 0, "saturation": 100}]})),
        "get_dynamic_light_effect_rules" => Ok(json!({"enable": false, "max_count": 2, "rule_list": [{"id": "L1", "scene_name": "", "enable": false}, {"id": "L2", "scene_name": "", "enable": false}], "start_index": 0, "sum": 2})),
        "set_dynamic_light_effect_rule_enable" => {
            info["dynamic_light_effect_enable"] = p["enable"].clone();
            info["dynamic_light_effect_id"] = p.get("id").cloned().unwrap_or(Value::Null);
            Ok(json!({}))
        }
        "set_lighting_effect" => {
            info["lighting_effect"] = json!({"enable": p["enable"], "name": p["name"], "id": p["id"]});
            Ok(json!({}))
        }
        "get_child_device_list" => {
            let start = p.get("start_index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let page: Vec<Value> = d.children.iter().skip(start).take(10).cloned().collect();
            Ok(json!({"child_device_list": page, "start_index": start, "sum": d.children.len()}))
        }
        "control_child" => {
            let id = p["device_id"].as_str().unwrap_or("");
            let on = p["requestData"]["params"]["device_on"].clone();
            if p["requestData"]["method"] == json!("get_temp_humidity_records") {
                // A made-up day: cool at night, warm in the afternoon, an hour without measurements.
                let day: Vec<(i64, i64)> = (0..96)
                    .map(|k| if (30..34).contains(&k) { (-1000, -1000) } else { let a = (k as f64 / 96.0 * std::f64::consts::TAU).sin(); (205 - (a * 24.0) as i64, 52 + (a * 9.0) as i64) })
                    .collect();
                let (temp, hum): (Vec<i64>, Vec<i64>) = day.into_iter().unzip();
                return Ok(json!({"responseData": {"error_code": 0, "result": {"past24h_temp": temp, "past24h_humidity": hum, "temp_unit": "celsius", "local_time": 0}}}));
            }
            match d.children.iter_mut().find(|c| c["device_id"] == json!(id)) {
                Some(c) if c.get("device_on").is_some() => {
                    c["device_on"] = on;
                    Ok(json!({"responseData": {"error_code": 0, "result": {}}}))
                }
                _ => Ok(json!({"responseData": {"error_code": -1}})),
            }
        }
        "get_latest_fw" => Ok(json!({"type": 2, "fw_ver": "1.3.0 Build 241201 Rel.54321", "need_to_upgrade": info["fw_ver"] != json!("1.3.0 Build 241201 Rel.54321"), "release_date": "2024-12-01", "release_note": "Improves stability.\nFixes a rare issue with schedules.", "fw_size": 1048576})),
        "fw_download" => {
            d.fw_running = true;
            d.fw_progress = 0;
            Ok(json!({}))
        }
        "get_fw_download_state" => {
            if d.fw_running {
                d.fw_progress += 25;
                if d.fw_progress > 125 {
                    d.fw_running = false;
                    d.rebooting_until = Some(Instant::now() + Duration::from_secs(6));
                    info["fw_ver"] = json!("1.3.0 Build 241201 Rel.54321");
                }
            }
            Ok(json!({"status": if d.fw_running { 2 } else { 0 }, "download_progress": d.fw_progress.min(100), "reboot_time": 5, "upgrade_time": 5, "auto_upgrade": false}))
        }
        _ => Err(-1),
    }
}

fn reply(r: Result<Value, i64>) -> Vec<u8> {
    match r {
        Ok(v) => json!({"error_code": 0, "result": v}).to_string().into_bytes(),
        Err(c) => json!({"error_code": c}).to_string().into_bytes(),
    }
}

// ---------------------------------------------------------------- KLAP

fn klap(devs: &Devices, ip: Ipv4Addr, r: &Req, s: &mut impl Write) {
    let mut all = devs.lock().unwrap();
    let d = all.get_mut(&ip).unwrap();
    let auth = crypto::AuthHash { version: crypto::KlapVersion::V2, hash: crypto::auth_hash_v2(&d.email, PASSWORD).to_vec() };
    if r.path == "/app/handshake1" {
        let remote = crypto::random(16);
        let mut body = remote.clone();
        body.extend(crypto::server_hash(&auth, &r.body, &remote));
        let cookie = crypto::hex_upper(&crypto::random(16));
        d.klap.insert(cookie.clone(), KlapS { local: r.body.clone(), remote, session: None });
        respond(s, 200, &body, Some(&format!("TP_SESSIONID={cookie};TIMEOUT=86400")));
    } else if r.path == "/app/handshake2" {
        let c = cookie_of(r);
        match d.klap.get_mut(&c) {
            Some(k) if crypto::client_hash(&auth, &k.local, &k.remote).as_slice() == r.body.as_slice() => {
                k.session = Some(crypto::KlapSession::new(&k.local, &k.remote, &auth.hash));
                respond(s, 200, b"", None);
            }
            _ => respond(s, 403, b"", None),
        }
    } else if let Some(q) = r.path.strip_prefix("/app/request?seq=") {
        let seq: i32 = q.parse().unwrap_or(0);
        let c = cookie_of(r);
        let Some(sess) = d.klap.get(&c).and_then(|k| k.session.as_ref()) else { return respond(s, 403, b"", None) };
        let (key, iv, sig) = (sess.key, sess.iv(seq), sess.sig);
        let Ok(plain) = crypto::cbc_decrypt(&key, &iv, &r.body[32.min(r.body.len())..]) else { return respond(s, 400, b"", None) };
        let v: Value = serde_json::from_slice(&plain).unwrap_or(Value::Null);
        let m = v["method"].as_str().unwrap_or("").to_string();
        eprintln!("{ip} klap {m}");
        let out = reply(method(d, &m, v.get("params").unwrap_or(&Value::Null)));
        let ct = crypto::cbc_encrypt(&key, &iv, &out);
        let mut body = crypto::sha256(&[&sig, &seq.to_be_bytes(), &ct]).to_vec();
        body.extend(ct);
        respond(s, 200, &body, None);
    } else {
        respond(s, 404, b"", None);
    }
}

// ---------------------------------------------------------------- securePassthrough

fn passthrough(devs: &Devices, ip: Ipv4Addr, r: &Req, s: &mut impl Write) {
    let mut all = devs.lock().unwrap();
    let d = all.get_mut(&ip).unwrap();
    if r.path.starts_with("/app/handshake1") {
        return respond(s, 404, b"", None);
    }
    let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
    if v["method"] == json!("handshake") {
        let pem = v["params"]["key"].as_str().unwrap_or("");
        let Ok(pk) = Rsa::public_key_from_pem(pem.as_bytes()) else { return respond(s, 200, br#"{"error_code":-1010}"#, None) };
        let (key, iv): ([u8; 16], [u8; 16]) = (crypto::random(16).try_into().unwrap(), crypto::random(16).try_into().unwrap());
        let mut kv = key.to_vec();
        kv.extend(iv);
        let mut enc = vec![0u8; pk.size() as usize];
        let n = pk.public_encrypt(&kv, &mut enc, Padding::PKCS1).unwrap();
        let cookie = crypto::hex_upper(&crypto::random(16));
        d.pt.insert(cookie.clone(), PtS { key, iv, token: None });
        return respond(s, 200, json!({"error_code": 0, "result": {"key": crypto::b64(&enc[..n])}}).to_string().as_bytes(), Some(&format!("TP_SESSIONID={cookie};TIMEOUT=1440")));
    }
    let c = cookie_of(r);
    let Some(sess) = d.pt.get(&c) else { return respond(s, 200, br#"{"error_code":9999}"#, None) };
    let (key, iv, token) = (sess.key, sess.iv, sess.token.clone());
    let inner = crypto::cbc_decrypt_b64(&key, &iv, v["params"]["request"].as_str().unwrap_or("")).ok().and_then(|p| serde_json::from_slice::<Value>(&p).ok()).unwrap_or(Value::Null);
    let m = inner["method"].as_str().unwrap_or("").to_string();
    eprintln!("{ip} passthrough {m}");
    let out = if m == "login_device" {
        let want_user = crypto::b64(crypto::hex(&crypto::sha1(&[d.email.as_bytes()])).as_bytes());
        let want_pw2 = crypto::b64(crypto::hex(&crypto::sha1(&[PASSWORD.as_bytes()])).as_bytes());
        if inner["params"]["username"] == json!(want_user) && inner["params"]["password2"] == json!(want_pw2) {
            let t = crypto::hex(&crypto::random(8));
            d.pt.get_mut(&c).unwrap().token = Some(t.clone());
            json!({"error_code": 0, "result": {"token": t}}).to_string().into_bytes()
        } else {
            br#"{"error_code":-1501}"#.to_vec()
        }
    } else {
        let given = r.path.split("token=").nth(1).map(str::to_string);
        if token.is_none() || given != token {
            br#"{"error_code":9999}"#.to_vec()
        } else {
            reply(method(d, &m, inner.get("params").unwrap_or(&Value::Null)))
        }
    };
    respond(s, 200, json!({"error_code": 0, "result": {"response": crypto::cbc_encrypt_b64(&key, &iv, &out)}}).to_string().as_bytes(), None);
}

// ---------------------------------------------------------------- cameras

fn cam_method(d: &mut Device, m: &str, p: &Value) -> Value {
    let c = &mut d.cam;
    let ptz = c.get("noptz").is_none();
    let res: Result<Value, i64> = match m {
        "getDeviceInfo" => Ok(json!({"device_info": {"basic_info": {"device_model": c["model"], "device_alias": c["name"], "device_type": "SMART.IPCAMERA", "sw_version": "1.4.6 Build 240101 rel.1234", "hw_version": "3.0", "mac": c["mac"]}}})),
        "getLensMaskConfig" => Ok(json!({"lens_mask": {"lens_mask_info": {"enabled": if c["privacy"] == json!(true) { "on" } else { "off" }}}})),
        "getAppComponentList" => Ok(json!({"app_component": {"app_component_list": if ptz { json!([{"name": "ptz", "version": 1}, {"name": "lensMask", "version": 1}]) } else { json!([{"name": "lensMask", "version": 1}]) }}})),
        "getPresetConfig" if ptz => Ok(json!({"preset": {"preset": {"id": ["1", "2"], "name": ["Gate", "Terrace"], "read_only": ["0", "0"]}}})),
        "setLensMaskConfig" => {
            c["privacy"] = json!(p["lens_mask"]["lens_mask_info"]["enabled"] == json!("on"));
            Ok(json!({}))
        }
        "motorMove" | "motorMoveToPreset" if ptz => Ok(json!({})),
        "rebootDevice" => {
            d.rebooting_until = Some(Instant::now() + Duration::from_secs(5));
            Ok(json!({}))
        }
        _ => Err(-40210),
    };
    let one = match res {
        Ok(v) => json!({"method": m, "result": v, "error_code": 0}),
        Err(e) => json!({"method": m, "error_code": e}),
    };
    json!({"error_code": 0, "result": {"responses": [one]}})
}

fn camera(devs: &Devices, ip: Ipv4Addr, r: &Req, s: &mut impl Write) {
    let mut all = devs.lock().unwrap();
    let d = all.get_mut(&ip).unwrap();
    let secret = crypto::CameraSecret::of(PASSWORD);
    if r.path == "/" {
        let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let p = &v["params"];
        eprintln!("{ip} camera login {}", p.get("sub_method").and_then(Value::as_str).unwrap_or("encrypt_type"));
        let out = match (d.proto, p.get("sub_method").and_then(Value::as_str)) {
            (Proto::CamTpap, Some("discover")) => json!({"error_code": 0, "result": {"tpap": {"pake": [2], "user_hash_type": 0}}}),
            (Proto::CamSecure, Some("discover")) => json!({"error_code": -40106}),
            (Proto::CamTpap, Some("pake_register")) => {
                let extra = json!({"type": "password_shadow", "params": {"passwd_id": 5, "passwd_prefix": "$5$MockSalt$"}});
                let cred = crypto::tpap_credential(&crypto::hex(&secret.md5), Some(&extra)).unwrap();
                let salt = crypto::random(16);
                let (w0, w1) = crypto::w0w1(&cred, &salt, 1000);
                let g = crypto::p256();
                let l = crypto::mul(&g, &w1, None).unwrap();
                let y = crypto::random_scalar();
                let yp = crypto::add(&g, &crypto::mul(&g, &y, None).unwrap(), &crypto::mul(&g, &w0, Some(&crypto::spake_n())).unwrap()).unwrap();
                let yb = crypto::encode_point(&g, &yp);
                let dev_random = crypto::random(32);
                let user_random = crypto::unb64(p["user_random"].as_str().unwrap_or("")).unwrap_or_default();
                let out = json!({"error_code": 0, "result": {"dev_salt": crypto::b64(&salt), "dev_share": crypto::b64(&yb), "dev_random": crypto::b64(&dev_random), "iterations": 1000, "cipher_suites": 1, "encryption": "aes_128_ccm", "extra_crypt": extra}});
                d.tpap_pending = Some(TpapPending { w0, l, y, yb, user_random, dev_random });
                out
            }
            (Proto::CamTpap, Some("pake_share")) => match d.tpap_pending.take() {
                None => json!({"error_code": -40401}),
                Some(tp) => {
                    let g = crypto::p256();
                    let xb = crypto::unb64(p["user_share"].as_str().unwrap_or("")).unwrap_or_default();
                    let x = crypto::decode_point(&g, &xb).unwrap();
                    let w0m = crypto::mul(&g, &tp.w0, Some(&crypto::spake_m())).unwrap();
                    let unm = crypto::add(&g, &x, &crypto::neg(&g, &w0m).unwrap()).unwrap();
                    let z = crypto::mul(&g, &tp.y, Some(&unm)).unwrap();
                    let v = crypto::mul(&g, &tp.y, Some(&tp.l)).unwrap();
                    let ctx = crypto::spake_context(&tp.user_random, &tp.dev_random);
                    let (_, conf, shared) = crypto::spake_keys(&ctx, &[], &[], &xb, &tp.yb, &crypto::encode_point(&g, &z), &crypto::encode_point(&g, &v), &crypto::fixed(&tp.w0));
                    let want = crypto::hmac_sha256(&conf[..32], &tp.yb);
                    let got = crypto::unb64(p["user_confirm"].as_str().unwrap_or("")).unwrap_or_default();
                    if want.as_slice() != got.as_slice() {
                        json!({"error_code": -40401})
                    } else {
                        let stok = crypto::hex(&crypto::random(16));
                        d.tpap.insert(stok.clone(), crypto::TpapSession::new(&shared, 1));
                        json!({"error_code": 0, "result": {"dev_confirm": crypto::b64(&crypto::hmac_sha256(&conf[32..], &xb)), "stok": stok, "start_seq": 1, "expired": 3600}})
                    }
                }
            },
            (Proto::CamSecure, None) => {
                let cnonce = p["cnonce"].as_str().unwrap_or("").to_string();
                match p.get("digest_passwd").and_then(Value::as_str) {
                    None => {
                        let nonce = crypto::hex_upper(&crypto::random(8));
                        d.secure_nonce = Some((cnonce.clone(), nonce.clone()));
                        json!({"error_code": -40413, "result": {"data": {"code": -40413, "encrypt_type": ["3"], "nonce": nonce, "device_confirm": crypto::device_confirm(&cnonce, &nonce, &secret.sha256_upper())}}})
                    }
                    Some(dp) => match d.secure_nonce.take() {
                        Some((c, n)) if c == cnonce && crypto::digest_passwd(&c, &n, &secret.sha256_upper()) == dp => {
                            let stok = crypto::hex(&crypto::random(16));
                            d.secure.insert(stok.clone(), crypto::CameraAesSession::new(&c, &n, &secret.sha256_upper(), 7));
                            json!({"error_code": 0, "result": {"stok": stok, "user_group": "root", "start_seq": 7}})
                        }
                        _ => json!({"error_code": -40413, "result": {"data": {"code": -40413}}}),
                    },
                }
            }
            _ => json!({"error_code": -40210}),
        };
        return respond(s, 200, out.to_string().as_bytes(), None);
    }
    let Some(stok) = r.path.strip_prefix("/stok=").and_then(|x| x.strip_suffix("/ds")).map(str::to_string) else { return respond(s, 404, b"", None) };
    match d.proto {
        Proto::CamTpap => {
            if r.body.len() < 20 || !d.tpap.contains_key(&stok) {
                return respond(s, 200, br#"{"error_code":-40401}"#, None);
            }
            let seq = i32::from_be_bytes(r.body[..4].try_into().unwrap());
            let sess = d.tpap.get(&stok).unwrap();
            let Ok(plain) = sess.decrypt(seq, &r.body) else { return respond(s, 200, br#"{"error_code":-40401}"#, None) };
            let (key, nonce) = (sess.key.clone(), sess.nonce(seq));
            let v: Value = serde_json::from_slice(&plain).unwrap_or(Value::Null);
            let req = &v["params"]["requests"][0];
            let m = req["method"].as_str().unwrap_or("").to_string();
            eprintln!("{ip} tpap {m}");
            let out = cam_method(d, &m, &req["params"]).to_string();
            let mut body = seq.to_be_bytes().to_vec();
            body.extend(crypto::ccm_encrypt(&key, &nonce, out.as_bytes()));
            respond(s, 200, &body, None);
        }
        Proto::CamSecure => {
            let Some(sess) = d.secure.get(&stok) else { return respond(s, 200, br#"{"error_code":-40401}"#, None) };
            let body_text = String::from_utf8_lossy(&r.body).to_string();
            let seq: i64 = r.headers.get("seq").and_then(|v| v.parse().ok()).unwrap_or(-1);
            if r.headers.get("tapo_tag").map(String::as_str) != Some(sess.tag(&body_text, seq).as_str()) {
                return respond(s, 200, br#"{"error_code":-40401}"#, None);
            }
            let v: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
            let inner: Value = sess.decrypt(v["params"]["request"].as_str().unwrap_or("")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            let req = &inner["params"]["requests"][0];
            let m = req["method"].as_str().unwrap_or("").to_string();
            eprintln!("{ip} secure {m}");
            let out = cam_method(d, &m, &req["params"]).to_string();
            let sess = d.secure.get(&stok).unwrap();
            respond(s, 200, json!({"seq": seq, "result": {"response": sess.encrypt(&out)}, "error_code": 0}).to_string().as_bytes(), None);
        }
        _ => respond(s, 404, b"", None),
    }
}

// ---------------------------------------------------------------- serving

fn rebooting(devs: &Devices, ip: Ipv4Addr) -> bool {
    let mut all = devs.lock().unwrap();
    let d = all.get_mut(&ip).unwrap();
    match d.rebooting_until {
        Some(t) if Instant::now() < t => true,
        Some(_) => {
            d.rebooting_until = None;
            d.klap.clear();
            d.pt.clear();
            d.tpap.clear();
            d.secure.clear();
            false
        }
        None => false,
    }
}

fn serve_http(devs: Devices, ip: Ipv4Addr, port: u16) {
    let l = TcpListener::bind((ip, port)).expect("bind http");
    for c in l.incoming().flatten() {
        let devs = devs.clone();
        std::thread::spawn(move || {
            let mut c: TcpStream = c;
            c.set_read_timeout(Some(Duration::from_secs(5))).ok();
            if rebooting(&devs, ip) {
                return;
            }
            let Some(r) = read_req(&mut c) else { return };
            let proto = devs.lock().unwrap()[&ip].proto;
            match proto {
                Proto::Klap => klap(&devs, ip, &r, &mut c),
                Proto::Passthrough => passthrough(&devs, ip, &r, &mut c),
                _ => respond(&mut c, 404, b"", None),
            }
        });
    }
}

fn self_signed() -> SslAcceptor {
    // The same key on every start (kept next to the binary), so the pinned fingerprint stays valid.
    let path = std::env::current_exe().map(|p| p.with_extension("key.pem")).unwrap_or_else(|_| "mock-tapo.key.pem".into());
    let rsa = std::fs::read(&path).ok().and_then(|b| Rsa::private_key_from_pem(&b).ok()).unwrap_or_else(|| {
        let r = Rsa::generate(2048).unwrap();
        let _ = std::fs::write(&path, r.private_key_to_pem().unwrap());
        r
    });
    let key = PKey::from_rsa(rsa).unwrap();
    let mut name = openssl::x509::X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "C200").unwrap();
    let name = name.build();
    let mut b = openssl::x509::X509::builder().unwrap();
    // Fixed dates too, for the same certificate every time.
    b.set_version(2).unwrap();
    b.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    b.set_subject_name(&name).unwrap();
    b.set_issuer_name(&name).unwrap();
    b.set_pubkey(&key).unwrap();
    b.set_not_before(&openssl::asn1::Asn1Time::from_unix(1_735_689_600).unwrap()).unwrap();
    b.set_not_after(&openssl::asn1::Asn1Time::from_unix(2_051_222_400).unwrap()).unwrap();
    b.sign(&key, openssl::hash::MessageDigest::sha256()).unwrap();
    let cert = b.build();
    eprintln!("camera certificate SHA-256: {}", crypto::hex_upper(&cert.digest(openssl::hash::MessageDigest::sha256()).unwrap()));
    let mut a = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls()).unwrap();
    a.set_private_key(&key).unwrap();
    a.set_certificate(&cert).unwrap();
    a.build()
}

fn serve_https(devs: Devices, ip: Ipv4Addr, port: u16, acceptor: Arc<SslAcceptor>) {
    let l = TcpListener::bind((ip, port)).expect("bind https");
    for c in l.incoming().flatten() {
        let (devs, acceptor) = (devs.clone(), acceptor.clone());
        std::thread::spawn(move || {
            c.set_read_timeout(Some(Duration::from_secs(5))).ok();
            if rebooting(&devs, ip) {
                return;
            }
            let Ok(mut s) = acceptor.accept(c) else { return };
            let Some(r) = read_req(&mut s) else { return };
            camera(&devs, ip, &r, &mut s);
        });
    }
}

fn serve_udp(devs: Devices, ip: Ipv4Addr, port: u16) {
    let sock = UdpSocket::bind((ip, port)).expect("bind udp");
    let mut buf = [0u8; 4096];
    while let Ok((n, from)) = sock.recv_from(&mut buf) {
        if n < 16 {
            continue;
        }
        let all = devs.lock().unwrap();
        let d = &all[&ip];
        let (model, ty, mac, enc, https, lv) = match d.proto {
            Proto::CamTpap | Proto::CamSecure => (d.cam["model"].as_str().unwrap_or("").to_string(), "SMART.IPCAMERA".to_string(), d.cam["mac"].as_str().unwrap_or("").to_string(), "AES", true, 2),
            Proto::Passthrough => (d.info["model"].as_str().unwrap_or("").into(), d.info["type"].as_str().unwrap_or("").into(), d.info["mac"].as_str().unwrap_or("").into(), "AES", false, 2),
            Proto::Klap => (d.info["model"].as_str().unwrap_or("").into(), d.info["type"].as_str().unwrap_or("").into(), d.info["mac"].as_str().unwrap_or("").into(), "KLAP", false, 2),
        };
        let mut out = buf[..16].to_vec();
        out.extend(json!({"result": {"device_id": "x", "device_type": ty, "device_model": format!("{model}(EU)"), "ip": ip.to_string(), "mac": mac, "mgt_encrypt_schm": {"is_support_https": https, "encrypt_type": enc, "http_port": 80, "lv": lv}}, "error_code": 0}).to_string().as_bytes());
        let _ = sock.send_to(&out, from);
    }
}

fn main() {
    let args: Vec<u16> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let (hp, sp, up) = (args.first().copied().unwrap_or(8080), args.get(1).copied().unwrap_or(8443), args.get(2).copied().unwrap_or(20002));
    let devs: Devices = Arc::new(Mutex::new(make_devices()));
    let acceptor = Arc::new(self_signed());
    let ips: Vec<(Ipv4Addr, Proto)> = devs.lock().unwrap().iter().map(|(ip, d)| (*ip, d.proto)).collect();
    for (ip, proto) in ips {
        let d = devs.clone();
        std::thread::spawn(move || serve_udp(d, ip, up));
        let d = devs.clone();
        if matches!(proto, Proto::CamTpap | Proto::CamSecure) {
            let a = acceptor.clone();
            std::thread::spawn(move || serve_https(d, ip, sp, a));
        } else {
            std::thread::spawn(move || serve_http(d, ip, hp));
        }
    }
    eprintln!("mock Tapo devices on 127.0.0.2-11 (http {hp}, https {sp}, udp {up})");
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}
