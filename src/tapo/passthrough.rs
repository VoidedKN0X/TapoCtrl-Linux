// SPDX-License-Identifier: GPL-3.0-only
//! securePassthrough for older plug and bulb firmware (PassthroughClient.kt), and the client that picks
//! between it and KLAP (SmartClient). The login uses only the saved account: version 2 (hashes) when the
//! device announced it, otherwise version 1 (the password itself, if kept) and then version 2. A device
//! that has spoken KLAP is never switched to securePassthrough.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::crypto::{self, CameraSecret, LegacySecret};
use super::klap::{self, HashSource, KlapClient};
use super::{Caller, Held, TResult, TapoError, now_ms, parse_reply};
use crate::net::http;

const SESSION_EXPIRED: i64 = 9999;
const LOGIN_ERROR: i64 = -1501;

/// What the saved account offers the older protocol and cameras.
#[derive(Clone)]
pub struct AccountParts {
    /// Whether any account is saved. Without one no device is contacted.
    pub saved: bool,
    /// Missing for an account saved before cameras and older firmware were supported.
    pub legacy: Option<LegacySecret>,
    pub camera: Option<CameraSecret>,
}

pub type PartsSource = Arc<dyn Fn() -> AccountParts + Send + Sync>;

struct Session {
    key: [u8; 16],
    iv: [u8; 16],
    cookie: Option<String>,
    expires_at: i64,
    token: Option<String>,
}

pub struct PassthroughClient {
    ip: Ipv4Addr,
    account: PartsSource,
    login_version: Arc<dyn Fn() -> Option<i64> + Send + Sync>,
    session: Mutex<Option<Session>>,
    held: Held,
    terminal_uuid: String,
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

impl PassthroughClient {
    pub fn new(ip: Ipv4Addr, account: PartsSource, login_version: Arc<dyn Fn() -> Option<i64> + Send + Sync>) -> Self {
        let terminal_uuid = crypto::b64(&crypto::md5(&[&crypto::random(16)]));
        Self { ip, account, login_version, session: Mutex::new(None), held: Held::default(), terminal_uuid }
    }

    pub fn reset(&self) {
        *self.session.lock().unwrap() = None;
        self.held.clear();
    }

    /// One securePassthrough round trip: the decrypted reply text.
    fn exchange(&self, s: &Session, json_text: &str) -> Result<Vec<u8>, Fail> {
        let body = json!({"method": "securePassthrough", "params": {"request": crypto::cbc_encrypt_b64(&s.key, &s.iv, json_text.as_bytes())}}).to_string();
        let path = s.token.as_ref().map(|t| format!("/app?token={t}")).unwrap_or_else(|| "/app".into());
        let reply = http::post(self.ip, &path, body.as_bytes(), s.cookie.as_deref(), 3000, 6000, "application/json").map_err(|e| Fail::Err(TapoError::unreachable(e)))?;
        if reply.code != 200 {
            return Err(TapoError::unreachable(format!("HTTP {}", reply.code)).into());
        }
        let outer: Value = serde_json::from_slice(&reply.body).map_err(TapoError::unreachable)?;
        let code = outer.get("error_code").and_then(Value::as_i64).unwrap_or(0);
        if code == SESSION_EXPIRED {
            return Err(Fail::Gone);
        }
        if code != 0 {
            return Err(TapoError::DeviceError(code, None).into());
        }
        let enc = outer.get("result").and_then(|r| r.get("response")).and_then(Value::as_str).ok_or_else(|| TapoError::unreachable("no response"))?;
        crypto::cbc_decrypt_b64(&s.key, &s.iv, enc).map_err(|e| TapoError::unreachable(e.0).into())
    }

    fn handshake(&self) -> TResult<Session> {
        let k = crypto::new_rsa();
        let reply = http::post(self.ip, "/app", crypto::handshake_body(&k).as_bytes(), None, 3000, 6000, "application/json").map_err(TapoError::unreachable)?;
        if reply.code != 200 {
            return Err(TapoError::unreachable(format!("HTTP {}", reply.code)));
        }
        let v: Value = serde_json::from_slice(&reply.body).map_err(TapoError::unreachable)?;
        let code = v.get("error_code").and_then(Value::as_i64).unwrap_or(0);
        if code != 0 {
            return Err(TapoError::DeviceError(code, None));
        }
        let key_b64 = v.get("result").and_then(|r| r.get("key")).and_then(Value::as_str).ok_or_else(|| TapoError::unreachable("no key"))?;
        let (key, iv) = crypto::passthrough_session_key(&k, key_b64).map_err(|e| TapoError::unreachable(e.0))?;
        let (cookie, timeout) = crypto::parse_cookie(&reply.cookies, true);
        // Renew 20 minutes before the device's TIMEOUT (24 h when it doesn't say), as python-kasa does.
        let secs = timeout.unwrap_or(86_400).clamp(1_500, 86_400);
        Ok(Session { key, iv, cookie, expires_at: now_ms() + (secs - 1_200) * 1000, token: None })
    }

    /// Handshake and login_device with your own account only.
    fn login(&self) -> TResult<Session> {
        let acct = (self.account)();
        if !acct.saved {
            return Err(TapoError::NoAccount);
        }
        let secret = acct.legacy.ok_or(TapoError::AccountIncomplete)?;
        let lv = (self.login_version)();
        self.held.check()?;
        let versions: Vec<bool> = if lv == Some(2) {
            vec![true]
        } else if secret.password.is_some() {
            vec![false, true]
        } else {
            vec![true]
        };
        for v2 in versions {
            let Some(params) = crypto::passthrough_login_params(&secret, v2) else { continue };
            // A fresh handshake for each login: after a refused login the old one is no longer accepted.
            let mut s = self.handshake()?;
            let req = json!({"method": "login_device", "params": params, "request_time_milis": now_ms()});
            let plain = match self.exchange(&s, &req.to_string()) {
                Ok(p) => p,
                Err(Fail::Err(e)) => return Err(e),
                Err(_) => return Err(TapoError::unreachable("session")),
            };
            let (code, result) = parse_reply(&plain)?;
            if code == LOGIN_ERROR {
                continue;
            }
            if code != 0 {
                return Err(TapoError::DeviceError(code, None));
            }
            let token = result.get("token").and_then(Value::as_str).ok_or_else(|| TapoError::unreachable("no token"))?;
            s.token = Some(token.to_string());
            return Ok(s);
        }
        // Refused. If the device may want version 1 and the password wasn't kept, say how to fix that.
        let e = if lv != Some(2) && secret.password.is_none() { TapoError::NeedsPassword } else { TapoError::WrongAccount };
        self.held.refused(&e, false);
        Err(e)
    }

    fn call_once(&self, slot: &mut Option<Session>, method: &str, params: &Option<Value>, retry: bool) -> Result<Value, Fail> {
        let valid = slot.as_ref().is_some_and(|s| s.token.is_some() && now_ms() < s.expires_at);
        if !valid {
            *slot = None;
            *slot = Some(self.login()?);
        }
        let s = slot.as_ref().expect("session");
        let mut req = json!({"method": method});
        if let Some(p) = params {
            req["params"] = p.clone();
        }
        req["request_time_milis"] = json!(now_ms());
        req["terminal_uuid"] = json!(self.terminal_uuid);
        let plain = match self.exchange(s, &req.to_string()) {
            Ok(p) => p,
            Err(Fail::Err(TapoError::Unreachable(e))) => {
                // Only reads are sent again: a command that changes the device may have arrived already.
                if retry && klap::retries_after_broken_connection(method) {
                    return Err(Fail::Retry);
                }
                return Err(TapoError::Unreachable(e).into());
            }
            // The device refused the session before acting: safe to log in again, once.
            Err(Fail::Gone) => return Err(if retry { Fail::Retry } else { TapoError::unreachable("session").into() }),
            Err(f) => return Err(f),
        };
        let (code, result) = parse_reply(&plain)?;
        if code == SESSION_EXPIRED && retry {
            return Err(Fail::Retry);
        }
        if code != 0 {
            return Err(TapoError::DeviceError(code, None).into());
        }
        Ok(result)
    }
}

impl Caller for PassthroughClient {
    fn call(&self, method: &str, params: Option<Value>) -> TResult<Value> {
        let mut slot = self.session.lock().unwrap();
        match self.call_once(&mut slot, method, &params, true) {
            Ok(v) => Ok(v),
            Err(Fail::Err(e)) => Err(e),
            Err(_) => {
                *slot = None;
                match self.call_once(&mut slot, method, &params, false) {
                    Ok(v) => Ok(v),
                    Err(Fail::Err(e)) => Err(e),
                    Err(_) => Err(TapoError::unreachable("retry")),
                }
            }
        }
    }
}

/// Which protocol a plug or bulb is known to speak, as saved with the device.
pub mod saved_protocol {
    pub const UNKNOWN: &str = "";
    pub const KLAP: &str = "klap";
    pub const PASSTHROUGH: &str = "passthrough";

    /// May TapoCtrl switch from KLAP to securePassthrough when handshake1 says "no KLAP here"? Only for
    /// a device never seen speaking KLAP.
    pub fn may_fall_back(saved: Option<&str>, klap_seen_here: bool) -> bool {
        !klap_seen_here && saved != Some(KLAP)
    }

    /// Whether to save `seen` over `saved`: anything is learnt, but KLAP is never replaced.
    pub fn may_record(saved: Option<&str>, seen: &str) -> bool {
        saved != Some(seen) && (saved != Some(KLAP) || seen == KLAP)
    }
}

/// The connection to one plug, bulb, strip, switch or hub: KLAP first; when the device has no KLAP
/// (before anything else is sent), securePassthrough from then on, unless it spoke KLAP before.
pub struct SmartClient {
    klap: KlapClient,
    legacy: PassthroughClient,
    saved_protocol: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    uses_legacy: AtomicBool,
    klap_seen: AtomicBool,
}

impl SmartClient {
    pub fn new(ip: Ipv4Addr, hashes: HashSource, parts: PartsSource, saved_protocol: Arc<dyn Fn() -> Option<String> + Send + Sync>, login_version: Arc<dyn Fn() -> Option<i64> + Send + Sync>) -> Self {
        Self { klap: KlapClient::new(ip, hashes), legacy: PassthroughClient::new(ip, parts, login_version), saved_protocol, uses_legacy: AtomicBool::new(false), klap_seen: AtomicBool::new(false) }
    }

    pub fn uses_legacy(&self) -> bool {
        self.uses_legacy.load(Ordering::SeqCst)
    }

    /// The protocol the last successful call used, or None before any.
    pub fn protocol(&self) -> Option<&'static str> {
        if self.uses_legacy() {
            Some(saved_protocol::PASSTHROUGH)
        } else if self.klap_seen.load(Ordering::SeqCst) {
            Some(saved_protocol::KLAP)
        } else {
            None
        }
    }

    pub fn reset(&self) {
        self.klap.reset();
        self.legacy.reset();
    }

    /// A refresh by hand: a login the device refused is tried once more. (With KLAP nothing is sent to a device that
    /// doesn't know the account.)
    pub fn ask_again(&self) {
        self.legacy.held.ask_again();
    }
}

impl Caller for SmartClient {
    fn call(&self, method: &str, params: Option<Value>) -> TResult<Value> {
        let saved = (self.saved_protocol)();
        // The address now belongs to a device saved as KLAP: KLAP again, never securePassthrough.
        if self.uses_legacy() && saved.as_deref() == Some(saved_protocol::KLAP) {
            self.uses_legacy.store(false, Ordering::SeqCst);
            self.legacy.reset();
        }
        if self.uses_legacy() {
            return self.legacy.call(method, params);
        }
        match self.klap.call(method, params.clone()) {
            Ok(v) => {
                self.klap_seen.store(true, Ordering::SeqCst);
                Ok(v)
            }
            Err(TapoError::LegacyFirmware) => {
                if !saved_protocol::may_fall_back(saved.as_deref(), self.klap_seen.load(Ordering::SeqCst)) {
                    return Err(TapoError::ProtocolChanged);
                }
                // KLAP stopped at handshake1, before the request was sent: it goes once, over the older protocol.
                self.uses_legacy.store(true, Ordering::SeqCst);
                self.legacy.call(method, params)
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::saved_protocol::*;

    #[test]
    fn klap_pinning() {
        assert!(may_fall_back(None, false));
        assert!(may_fall_back(Some(PASSTHROUGH), false));
        assert!(!may_fall_back(Some(KLAP), false));
        assert!(!may_fall_back(None, true));
        assert!(may_record(None, KLAP));
        assert!(may_record(Some(UNKNOWN), PASSTHROUGH));
        assert!(!may_record(Some(KLAP), PASSTHROUGH));
        assert!(!may_record(Some(KLAP), KLAP));
        assert!(may_record(Some(PASSTHROUGH), KLAP));
    }
}
