// SPDX-License-Identifier: GPL-3.0-only
//! Tapo cameras over HTTPS on port 443, trusting only the certificate you confirmed (Camera.kt,
//! CameraClient.kt). The login is picked as pytapo does: `login` with sub_method "discover" (no
//! password); a camera that offers TPAP gets the SPAKE2+ login; otherwise the encrypt_type 3 login,
//! where the camera proves it knows the password before anything derived from it is sent; a camera
//! that offers only another encrypt_type gets the older hashed login. The user is always "admin" with
//! the Tapo account's password. Every request is one method inside a multipleRequest.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use super::crypto::{self, CAMERA_USER, CameraAesSession, CameraSecret, TpapSession};
use super::klap::retries_after_broken_connection;
use super::passthrough::PartsSource;
use super::{Caller, Held, TResult, TapoError, now_ms};
use crate::net::http;

pub const PTZ: &str = "ptz";
pub const LENS_MASK: &str = "lensMask";
/// Pan and tilt steps per tap: python-kasa's defaults.
pub const PAN_STEP: i64 = 30;
pub const TILT_STEP: i64 = 10;

/// A position saved on a camera that pans and tilts.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub id: String,
    pub name: String,
}

/// What TapoCtrl knows about a camera.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CameraStatus {
    pub model: String,
    pub name: String,
    pub kind_type: String,
    pub fw_version: Option<String>,
    pub hw_version: Option<String>,
    pub mac: Option<String>,
    /// Privacy mode (the lens mask): true = on, the camera doesn't record or stream.
    pub privacy: Option<bool>,
    pub components: Vec<String>,
    pub presets: Vec<Preset>,
}

impl CameraStatus {
    pub fn can_pan_tilt(&self) -> bool {
        self.components.iter().any(|c| c == PTZ)
    }
}

pub fn device_info_params() -> Value {
    json!({"device_info": {"name": ["basic_info"]}})
}
pub fn lens_mask_params() -> Value {
    json!({"lens_mask": {"name": ["lens_mask_info"]}})
}
pub fn components_params() -> Value {
    json!({"app_component": {"name": "app_component_list"}})
}
pub fn presets_params() -> Value {
    json!({"preset": {"name": ["preset"]}})
}
pub fn set_lens_mask_params(on: bool) -> Value {
    json!({"lens_mask": {"lens_mask_info": {"enabled": if on { "on" } else { "off" }}}})
}
pub fn move_params(x: i64, y: i64) -> Value {
    json!({"motor": {"move": {"x_coord": x.to_string(), "y_coord": y.to_string()}}})
}
pub fn goto_preset_params(id: &str) -> Value {
    json!({"preset": {"goto_preset": {"id": id}}})
}
/// pytapo's reboot for cameras.
pub fn reboot_params() -> Value {
    json!({"system": {"reboot": "null"}})
}

fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn parse_info(r: &Value) -> CameraStatus {
    let empty = Map::new();
    let b = r.get("device_info").and_then(|d| d.get("basic_info")).and_then(Value::as_object).unwrap_or(&empty);
    CameraStatus {
        model: text(b.get("device_model")).unwrap_or_default(),
        name: text(b.get("device_alias")).or_else(|| text(b.get("device_name"))).unwrap_or_default(),
        kind_type: text(b.get("device_type")).unwrap_or_else(|| "SMART.IPCAMERA".into()),
        fw_version: text(b.get("sw_version")),
        hw_version: text(b.get("hw_version")),
        mac: text(b.get("mac")),
        ..Default::default()
    }
}

pub fn parse_lens_mask(r: &Value) -> Option<bool> {
    match r.get("lens_mask")?.get("lens_mask_info")?.get("enabled")?.as_str()? {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

pub fn parse_components(r: &Value) -> Vec<String> {
    r.get("app_component").and_then(|a| a.get("app_component_list")).and_then(Value::as_array).map(|a| a.iter().filter_map(|c| text(c.get("name"))).collect()).unwrap_or_default()
}

/// {"preset":{"preset":{"id":["1",…],"name":["Door",…]}}}: ids and names side by side.
pub fn parse_presets(r: &Value) -> Vec<Preset> {
    let Some(p) = r.get("preset").and_then(|p| p.get("preset")) else { return vec![] };
    let list = |k: &str| -> Vec<String> { p.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| text(Some(v))).collect()).unwrap_or_default() };
    let (ids, names) = (list("id"), list("name"));
    ids.iter().enumerate().map(|(i, id)| Preset { id: id.clone(), name: names.get(i).filter(|n| !n.trim().is_empty()).cloned().unwrap_or_else(|| id.clone()) }).take(64).collect()
}

// ---------------------------------------------------------------- the client

const SESSION_EXPIRED: i64 = -40401;
const INVALID_NONCE: i64 = -40413;
const TPAP_REQUIRED: i64 = -40211;
const DEVICE_BLOCKED: i64 = -40404;
const TPAP_SESSION_ERRORS: [i64; 2] = [-40401, -40421];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Tpap,
    Secure,
    Hashed,
}

enum Session {
    Secure(CameraAesSession, String),
    Hashed(String),
    Tpap(TpapSession, String, i64),
}

struct State {
    session: Option<Session>,
    kind: Option<Kind>,
    tpap_user_hash_type: Option<i64>,
    /// Which TPAP passcode worked, so a re-login never spends a failed attempt on the other one.
    tpap_passcode: Option<usize>,
    /// This login sent something made from the password.
    sent: bool,
}

pub struct CameraClient {
    pub ip: Ipv4Addr,
    /// The certificate fingerprint you confirmed; none or empty means nothing is sent.
    pin: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    account: PartsSource,
    state: Mutex<State>,
    held: Held,
}

enum Fail {
    Retry,
    Gone,
    Err(TapoError),
}

impl From<TapoError> for Fail {
    fn from(e: TapoError) -> Self {
        Fail::Err(e)
    }
}

fn code_of(v: &Value) -> i64 {
    v.get("error_code").and_then(|c| c.as_i64().or_else(|| c.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0)
}

/// The field names of a reply and of its result (never values), for an error message.
pub fn field_names(r: &Value) -> String {
    let mut top: Vec<&String> = r.as_object().map(|o| o.keys().collect()).unwrap_or_default();
    top.sort();
    let mut s = top.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(",");
    if let Some(inner) = r.get("result").and_then(Value::as_object) {
        let mut k: Vec<&String> = inner.keys().collect();
        k.sort();
        s.push_str(&format!("; result: {}", k.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(",")));
    }
    s.chars().take(160).collect()
}

/// Seconds left on a login lockout, if the reply reports one; Err(Locked(None)) when it says blocked.
pub fn lockout(r: &Value) -> TResult<Option<i64>> {
    for holder in [r.get("error_info"), r.get("data"), r.get("result").and_then(|x| x.get("data"))] {
        let Some(o) = holder.filter(|h| h.is_object()) else { continue };
        if let Some(left) = text(o.get("sec_left")).and_then(|s| s.parse::<i64>().ok()).filter(|l| *l > 0) {
            return Ok(Some(left));
        }
        if o.get("code").and_then(Value::as_i64) == Some(DEVICE_BLOCKED) {
            return Err(TapoError::Locked(None));
        }
    }
    Ok(None)
}

fn check_lockout(r: &Value) -> TResult<()> {
    match lockout(r)? {
        Some(s) => Err(TapoError::Locked(Some(s))),
        None => Ok(()),
    }
}

/// The result of the one method in a multipleRequest reply.
pub fn unwrap(reply: &Value) -> TResult<Value> {
    let top = code_of(reply);
    if top != 0 {
        return Err(TapoError::DeviceError(top, None));
    }
    let responses = reply.get("result").and_then(|r| r.get("responses")).and_then(Value::as_array).ok_or_else(|| TapoError::unreachable("no responses"))?;
    let first = responses.first().filter(|f| f.is_object()).ok_or_else(|| TapoError::unreachable("empty responses"))?;
    let code = code_of(first);
    if code != 0 {
        return Err(TapoError::DeviceError(code, None));
    }
    Ok(first.get("result").cloned().unwrap_or(Value::Null))
}

fn parse(bytes: &[u8]) -> TResult<Value> {
    let v: Value = serde_json::from_slice(bytes).map_err(TapoError::unreachable)?;
    if v.is_object() { Ok(v) } else { Err(TapoError::unreachable("not an object")) }
}

impl CameraClient {
    pub fn new(ip: Ipv4Addr, pin: Arc<dyn Fn() -> Option<String> + Send + Sync>, account: PartsSource) -> Self {
        Self { ip, pin, account, state: Mutex::new(State { session: None, kind: None, tpap_user_hash_type: None, tpap_passcode: None, sent: false }), held: Held::default() }
    }

    pub fn reset(&self) {
        self.state.lock().unwrap().session = None;
        self.held.clear();
    }

    /// A refresh by hand: a login the camera refused is tried once more.
    pub fn ask_again(&self) {
        self.held.ask_again();
    }

    fn pin(&self) -> TResult<String> {
        (self.pin)().filter(|p| !p.trim().is_empty()).ok_or(TapoError::CertificateChanged)
    }

    fn headers(&self, content_type: &str) -> Vec<(&'static str, String)> {
        vec![
            ("Content-Type", content_type.to_string()),
            ("Accept", content_type.split(';').next().unwrap_or("").to_string()),
            ("requestByApp", "true".into()),
            ("User-Agent", "Tapo CameraClient Android".into()),
            ("Referer", format!("https://{}:443", self.ip)),
        ]
    }

    fn post(&self, path: &str, body: &[u8], headers: &[(&'static str, String)]) -> Result<http::Reply, TapoError> {
        let pin = self.pin()?;
        http::post_pinned(self.ip, &pin, path, body, headers, 4000, 10_000).map_err(|e| if http::is_pin_mismatch(&e) { TapoError::CertificateChanged } else { TapoError::unreachable(e) })
    }

    /// One login step: {"method":"login","params":…} to "/", the reply as JSON (also for HTTP errors).
    fn post_login(&self, params: Value) -> TResult<Value> {
        let body = json!({"method": "login", "params": params}).to_string();
        let r = self.post("/", body.as_bytes(), &self.headers("application/json; charset=UTF-8"))?;
        parse(&r.body).map_err(|_| TapoError::unreachable(format!("HTTP {}", r.code)))
    }

    fn login(&self, st: &mut State) -> TResult<Session> {
        self.held.check()?;
        st.sent = false;
        let knew = st.tpap_passcode.is_some();
        self.login_now(st).inspect_err(|e| {
            if st.sent {
                self.held.refused(e, knew);
            }
        })
    }

    fn login_now(&self, st: &mut State) -> TResult<Session> {
        st.session = None;
        self.pin()?;
        let acct = (self.account)();
        if !acct.saved {
            return Err(TapoError::NoAccount);
        }
        let secret = acct.camera.ok_or(TapoError::AccountIncomplete)?;
        match st.kind {
            Some(Kind::Tpap) => self.login_tpap(st, &secret),
            Some(Kind::Hashed) => self.login_hashed(st, &secret),
            Some(Kind::Secure) => self.login_secure(st, &secret),
            None => {
                let discover = self.post_login(json!({"sub_method": "discover"}))?;
                check_lockout(&discover)?;
                let tpap = discover.get("result").and_then(|r| r.get("tpap"));
                let pake: Vec<i64> = tpap.and_then(|t| t.get("pake")).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
                if pake.contains(&2) {
                    st.kind = Some(Kind::Tpap);
                    st.tpap_user_hash_type = tpap.and_then(|t| t.get("user_hash_type")).and_then(Value::as_i64);
                    self.login_tpap(st, &secret)
                } else {
                    self.login_secure(st, &secret)
                }
            }
        }
    }

    /// encrypt_type 3: step 1 without a password; step 2 only if the camera proved it knows yours.
    fn login_secure(&self, st: &mut State, secret: &CameraSecret) -> TResult<Session> {
        let cnonce = crypto::hex_upper(&crypto::random(8));
        let r = self.post_login(json!({"cnonce": cnonce, "encrypt_type": "3", "username": CAMERA_USER}))?;
        let code = code_of(&r);
        if code == TPAP_REQUIRED {
            st.kind = Some(Kind::Tpap);
            return self.login_tpap(st, secret);
        }
        check_lockout(&r)?;
        let data = r.get("result").and_then(|x| x.get("data"));
        let nonce = data.and_then(|d| text(d.get("nonce")));
        let confirm = data.and_then(|d| text(d.get("device_confirm")));
        if let (INVALID_NONCE, Some(nonce), Some(confirm)) = (code, nonce, confirm) {
            st.kind = Some(Kind::Secure);
            // Not a camera on your account: stop here, nothing derived from the password was sent.
            let pwd = crypto::match_confirm(secret, &cnonce, &nonce, &confirm).ok_or(TapoError::WrongAccount)?;
            st.sent = true;
            let r2 = self.post_login(json!({"cnonce": cnonce, "encrypt_type": "3", "digest_passwd": crypto::digest_passwd(&cnonce, &nonce, &pwd), "username": CAMERA_USER}))?;
            let code2 = code_of(&r2);
            check_lockout(&r2)?;
            if code2 == INVALID_NONCE {
                return Err(TapoError::WrongAccount);
            }
            if code2 != 0 {
                return Err(TapoError::DeviceError(code2, Some("login encrypt_type 3, step 2".into())));
            }
            let result = r2.get("result").ok_or_else(|| TapoError::unreachable("no result"))?;
            let stok = text(result.get("stok")).ok_or_else(|| TapoError::unreachable("no stok"))?;
            let seq = result.get("start_seq").and_then(|s| s.as_i64().or_else(|| s.as_str().and_then(|x| x.parse().ok()))).ok_or_else(|| TapoError::unreachable("no start_seq"))?;
            return Ok(Session::Secure(CameraAesSession::new(&cnonce, &nonce, &pwd, seq), stok));
        }
        let types: Option<Vec<String>> = data.and_then(|d| d.get("encrypt_type")).and_then(Value::as_array).map(|a| a.iter().filter_map(|t| text(Some(t))).collect());
        if let Some(t) = types.filter(|t| t != &vec!["3".to_string()]) {
            let _ = t;
            st.kind = Some(Kind::Hashed);
            return self.login_hashed(st, secret);
        }
        if code == 0 {
            return Err(TapoError::Unsupported(format!("login encrypt_type 3, step 1: no nonce (fields: {})", field_names(&r))));
        }
        Err(TapoError::DeviceError(code, Some("login encrypt_type 3, step 1".into())))
    }

    /// The older login some camera firmware offers: the MD5 of the password, over the pinned connection.
    fn login_hashed(&self, st: &mut State, secret: &CameraSecret) -> TResult<Session> {
        st.sent = true;
        let r = self.post_login(json!({"hashed": true, "password": secret.md5_upper(), "username": CAMERA_USER}))?;
        check_lockout(&r)?;
        match (code_of(&r), r.get("result").and_then(|x| text(x.get("stok")))) {
            (0, Some(stok)) => Ok(Session::Hashed(stok)),
            _ => Err(TapoError::WrongAccount),
        }
    }

    /// TPAP: pake_register, then pake_share with the SPAKE2+ proof; the camera's proof is checked.
    fn login_tpap(&self, st: &mut State, secret: &CameraSecret) -> TResult<Session> {
        let passcodes = crypto::tpap_passcodes(secret);
        // First login: the app's order. Re-login: only the passcode that worked, once more after 2 s
        // (a C200 on 1.4.6 refuses the first pake_share after a session ends, as pytapo notes).
        let attempts: Vec<usize> = match st.tpap_passcode {
            Some(k) => vec![k, k],
            None => (0..passcodes.len()).collect(),
        };
        for (n, &index) in attempts.iter().enumerate() {
            if n > 0 && index == attempts[n - 1] {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            if let Some(s) = self.tpap_once(st, &passcodes[index])? {
                st.tpap_passcode = Some(index);
                return Ok(s);
            }
        }
        Err(TapoError::WrongAccount)
    }

    /// One SPAKE2+ exchange; None when the camera refused this passcode.
    fn tpap_once(&self, st: &mut State, passcode: &str) -> TResult<Option<Session>> {
        let user_random = crypto::random(32);
        let register = self.post_login(json!({
            "sub_method": "pake_register",
            "username": crypto::tpap_user(st.tpap_user_hash_type),
            "user_random": crypto::b64(&user_random),
            "cipher_suites": [1],
            "encryption": ["aes_128_ccm"],
            "passcode_type": "userpw",
        }))?;
        check_lockout(&register)?;
        let Some(reg) = register.get("result").and_then(Value::as_object) else {
            let c = register.get("error_code").and_then(Value::as_i64).unwrap_or(-1);
            return Err(TapoError::DeviceError(c, Some("TPAP pake_register".into())));
        };
        // Everything checked before anything derived from the password is sent (pake_share).
        let registration = crypto::tpap_registration(reg).map_err(|e| TapoError::Unsupported(format!("TPAP pake_register: {}", e.0)))?;
        let credential = crypto::tpap_credential(passcode, registration.extra_crypt.as_ref()).map_err(|e| TapoError::Unsupported(format!("TPAP pake_register: {}", e.0)))?;
        let (w0, w1) = crypto::w0w1(&credential, &registration.salt, registration.iterations);
        let x = crypto::random_scalar();
        let proof = crypto::spake_prove(&w0, &w1, &x, &crypto::spake_context(&user_random, &registration.device_random), &[], &[], &registration.device_share)
            .ok_or_else(|| TapoError::Unsupported(format!("TPAP pake_register: dev_share isn't a usable P-256 point ({} bytes)", registration.device_share.len())))?;
        st.sent = true;
        let share = self.post_login(json!({"sub_method": "pake_share", "user_share": crypto::b64(&proof.share), "user_confirm": crypto::b64(&proof.confirm)}))?;
        check_lockout(&share)?;
        let Some(result) = share.get("result").filter(|r| r.is_object()) else {
            let c = share.get("error_code").and_then(Value::as_i64).unwrap_or(-1);
            if c == SESSION_EXPIRED {
                return Ok(None);
            }
            return Err(TapoError::DeviceError(c, Some("TPAP pake_share".into())));
        };
        let dev_confirm = text(result.get("dev_confirm")).map(|c| crypto::unb64(&c).ok_or_else(|| TapoError::unreachable("Base64"))).transpose()?;
        if !dev_confirm.is_some_and(|c| proof.verify(&c)) {
            return Err(TapoError::WrongAccount);
        }
        let stok = text(result.get("stok")).ok_or_else(|| TapoError::unreachable("no stok"))?;
        let seq = text(result.get("start_seq")).and_then(|s| s.parse::<i32>().ok()).ok_or_else(|| TapoError::unreachable("no start_seq"))?;
        let expired = text(result.get("expired")).and_then(|s| s.parse::<i64>().ok()).filter(|e| *e > 0).unwrap_or(3600);
        Ok(Some(Session::Tpap(TpapSession::new(&proof.shared_key, seq), stok, now_ms() + expired.min(86_400) * 1000)))
    }

    /// One request over the session; the reply as JSON.
    fn exchange(&self, s: &mut Session, request: &str) -> Result<Value, Fail> {
        match s {
            Session::Secure(aes, stok) => {
                let body = json!({"method": "securePassthrough", "params": {"request": aes.encrypt(request)}}).to_string();
                let seq = aes.next_seq();
                let mut h = self.headers("application/json; charset=UTF-8");
                h.push(("Seq", seq.to_string()));
                h.push(("Tapo_tag", aes.tag(&body, seq)));
                let r = self.post(&format!("/stok={stok}/ds"), body.as_bytes(), &h)?;
                // 401: the session expired; 500: another app opened one. The request wasn't carried out.
                if r.code == 401 || r.code == 500 {
                    return Err(Fail::Gone);
                }
                if r.code != 200 {
                    return Err(TapoError::unreachable(format!("HTTP {}", r.code)).into());
                }
                let outer = parse(&r.body)?;
                if code_of(&outer) == SESSION_EXPIRED {
                    return Err(Fail::Gone);
                }
                match outer.get("result").and_then(|x| x.get("response")).and_then(Value::as_str) {
                    // Cameras answer some requests unencrypted.
                    None => Ok(outer),
                    Some(enc) => Ok(parse(aes.decrypt(enc).map_err(|e| TapoError::unreachable(e.0))?.as_bytes())?),
                }
            }
            Session::Hashed(stok) => {
                let r = self.post(&format!("/stok={stok}/ds"), request.as_bytes(), &self.headers("application/json; charset=UTF-8"))?;
                if r.code == 401 {
                    return Err(Fail::Gone);
                }
                if r.code != 200 {
                    return Err(TapoError::unreachable(format!("HTTP {}", r.code)).into());
                }
                let v = parse(&r.body)?;
                if code_of(&v) == SESSION_EXPIRED {
                    return Err(Fail::Gone);
                }
                Ok(v)
            }
            Session::Tpap(tpap, stok, _) => {
                let (seq, body) = tpap.encrypt(request.as_bytes());
                let r = self.post(&format!("/stok={stok}/ds"), &body, &self.headers("application/octet-stream"))?;
                if r.code != 200 && r.body.is_empty() {
                    return Err(TapoError::unreachable(format!("HTTP {}", r.code)).into());
                }
                // Decrypt first, JSON second; a reply that doesn't decrypt but is JSON is a refusal.
                match tpap.decrypt(seq, &r.body) {
                    Ok(plain) => Ok(parse(&plain)?),
                    Err(e) => {
                        let code = serde_json::from_slice::<Value>(&r.body).ok().and_then(|v| v.get("error_code").and_then(Value::as_i64));
                        match code {
                            None => Err(TapoError::unreachable(e.0).into()),
                            Some(c) if TPAP_SESSION_ERRORS.contains(&c) => Err(Fail::Gone),
                            Some(c) => Err(TapoError::DeviceError(c, None).into()),
                        }
                    }
                }
            }
        }
    }

    fn call_once(&self, st: &mut State, method: &str, params: &Option<Value>, retry: bool) -> Result<Value, Fail> {
        let valid = match &st.session {
            Some(Session::Tpap(_, _, exp)) => now_ms() < *exp,
            Some(_) => true,
            None => false,
        };
        if !valid {
            let s = self.login(st)?;
            st.session = Some(s);
        }
        let mut one = json!({"method": method});
        if let Some(p) = params {
            one["params"] = p.clone();
        }
        let request = json!({"method": "multipleRequest", "params": {"requests": [one]}}).to_string();
        let reply = match self.exchange(st.session.as_mut().expect("session"), &request) {
            Ok(r) => r,
            Err(Fail::Err(TapoError::Unreachable(e))) => {
                // Only reads are sent again after a broken connection: a command may have arrived already.
                if retry && retries_after_broken_connection(method) {
                    return Err(Fail::Retry);
                }
                return Err(TapoError::Unreachable(e).into());
            }
            Err(Fail::Gone) => return Err(if retry { Fail::Retry } else { TapoError::unreachable("session").into() }),
            Err(f) => return Err(f),
        };
        Ok(unwrap(&reply)?)
    }
}

impl Caller for CameraClient {
    fn call(&self, method: &str, params: Option<Value>) -> TResult<Value> {
        let mut st = self.state.lock().unwrap();
        match self.call_once(&mut st, method, &params, true) {
            Ok(v) => Ok(v),
            Err(Fail::Err(e)) => Err(e),
            Err(_) => {
                st.session = None;
                match self.call_once(&mut st, method, &params, false) {
                    Ok(v) => Ok(v),
                    Err(Fail::Err(e)) => Err(e),
                    Err(_) => Err(TapoError::unreachable("retry")),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing() {
        let info = parse_info(&json!({"device_info":{"basic_info":{"device_model":"C200","device_alias":"Hall","sw_version":"1.4.6 Build 1","mac":"AA-BB"}}}));
        assert_eq!((info.model.as_str(), info.name.as_str(), info.kind_type.as_str()), ("C200", "Hall", "SMART.IPCAMERA"));
        assert_eq!(parse_lens_mask(&json!({"lens_mask":{"lens_mask_info":{"enabled":"on"}}})), Some(true));
        assert_eq!(parse_components(&json!({"app_component":{"app_component_list":[{"name":"ptz","version":1},{"name":"lensMask"}]}})), vec!["ptz", "lensMask"]);
        let p = parse_presets(&json!({"preset":{"preset":{"id":["1","2"],"name":["Door",""]}}}));
        assert_eq!(p, vec![Preset { id: "1".into(), name: "Door".into() }, Preset { id: "2".into(), name: "2".into() }]);
        assert_eq!(unwrap(&json!({"error_code":0,"result":{"responses":[{"method":"x","result":{"a":1},"error_code":0}]}})).unwrap(), json!({"a":1}));
        assert_eq!(unwrap(&json!({"result":{"responses":[{"error_code":-40210}]}})), Err(TapoError::DeviceError(-40210, None)));
        assert!(matches!(unwrap(&json!({"result":{}})), Err(TapoError::Unreachable(_))));
        assert_eq!(lockout(&json!({"result":{"data":{"sec_left":120}}})), Ok(Some(120)));
        assert_eq!(lockout(&json!({"data":{"code":-40404}})), Err(TapoError::Locked(None)));
        assert_eq!(move_params(-30, 0), json!({"motor":{"move":{"x_coord":"-30","y_coord":"0"}}}));
    }

    #[test]
    fn no_pin_sends_nothing() {
        let c = CameraClient::new("10.255.255.1".parse().unwrap(), Arc::new(|| None), Arc::new(|| super::super::passthrough::AccountParts { saved: true, legacy: None, camera: Some(CameraSecret::of("x")) }));
        assert_eq!(c.call("getDeviceInfo", None), Err(TapoError::CertificateChanged));
    }
}
