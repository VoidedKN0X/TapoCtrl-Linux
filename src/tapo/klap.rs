// SPDX-License-Identifier: GPL-3.0-only
//! A KLAP connection to one plug or bulb (KlapClient.kt). Requests are serialised; the session is set
//! up on first use and again after it expires, after a 401/403, or after the device stops
//! understanding it (for example after a reboot). Only the saved account's hashes are ever tried: no
//! match is [TapoError::WrongAccount] and the handshake stops before handshake2.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::crypto::{self, AuthHash, KlapSession};
use super::{Caller, TResult, TapoError, methods, now_ms, parse_reply};
use crate::net::http;

const SESSION_EXPIRED: i64 = 9999;

/// The saved account's KLAP hashes (v2 then v1); empty when none is saved.
pub type HashSource = Arc<dyn Fn() -> Vec<AuthHash> + Send + Sync>;

struct State {
    session: Option<KlapSession>,
    cookie: Option<String>,
    expires_at: i64,
}

pub struct KlapClient {
    pub ip: Ipv4Addr,
    account: HashSource,
    state: Mutex<State>,
}

enum Fail {
    Retry,
    Err(TapoError),
}

impl From<TapoError> for Fail {
    fn from(e: TapoError) -> Self {
        Fail::Err(e)
    }
}

/// Whether a call may be repeated after a broken connection or an unreadable reply. Only reads: a write
/// the device may already have carried out is never sent twice.
pub fn retries_after_broken_connection(method: &str) -> bool {
    methods::is_read(method)
}

/// Picks the login for a handshake1 reply: only the saved account's hashes.
pub fn choose_auth<'a>(account: &'a [AuthHash], local: &[u8], remote: &[u8], server: &[u8]) -> TResult<&'a AuthHash> {
    if account.is_empty() {
        return Err(TapoError::NoAccount);
    }
    crypto::klap_match(account, local, remote, server).ok_or(TapoError::WrongAccount)
}

impl KlapClient {
    pub fn new(ip: Ipv4Addr, account: HashSource) -> Self {
        Self { ip, account, state: Mutex::new(State { session: None, cookie: None, expires_at: 0 }) }
    }

    pub fn reset(&self) {
        let mut s = self.state.lock().unwrap();
        s.session = None;
        s.cookie = None;
        s.expires_at = 0;
    }

    fn handshake(&self, st: &mut State) -> TResult<()> {
        st.session = None;
        st.cookie = None;
        // Only your own account: without it nothing is tried, so the device isn't contacted.
        let account = (self.account)();
        if account.is_empty() {
            return Err(TapoError::NoAccount);
        }
        let local = crypto::random(16);
        let h1 = http::post(self.ip, "/app/handshake1", &local, None, 3000, 6000, "application/octet-stream").map_err(TapoError::unreachable)?;
        if matches!(h1.code, 404 | 405 | 501) {
            return Err(TapoError::LegacyFirmware);
        }
        if h1.code != 200 {
            return Err(TapoError::unreachable(format!("HTTP {}", h1.code)));
        }
        if h1.body.len() != 48 {
            return Err(TapoError::LegacyFirmware);
        }
        let (remote, server) = (&h1.body[..16], &h1.body[16..48]);
        let (cookie, timeout) = crypto::parse_cookie(&h1.cookies, false);
        let auth = choose_auth(&account, &local, remote, server)?.clone();
        st.cookie = cookie;
        let h2 = http::post(self.ip, "/app/handshake2", &crypto::client_hash(&auth, &local, remote), st.cookie.as_deref(), 3000, 6000, "application/octet-stream").map_err(TapoError::unreachable)?;
        if h2.code != 200 {
            return Err(TapoError::WrongAccount);
        }
        st.session = Some(KlapSession::new(&local, remote, &auth.hash));
        // Renew a little before the device's own TIMEOUT (seconds; 24 h when it doesn't say).
        let t = timeout.unwrap_or(86_400).clamp(60, 86_400);
        st.expires_at = now_ms() + (t - 30) * 1000;
        Ok(())
    }

    fn call_once(&self, st: &mut State, method: &str, params: &Option<Value>, retry: bool) -> Result<Value, Fail> {
        if st.session.is_none() || now_ms() >= st.expires_at {
            self.handshake(st)?;
        }
        let mut req = json!({"method": method});
        if let Some(p) = params {
            req["params"] = p.clone();
        }
        req["requestTimeMils"] = json!(now_ms());
        let s = st.session.as_mut().expect("session");
        let (seq, body) = s.encrypt(req.to_string().as_bytes());
        let reply = match http::post(self.ip, &format!("/app/request?seq={seq}"), &body, st.cookie.as_deref(), 3000, 6000, "application/octet-stream") {
            Ok(r) => r,
            Err(e) => {
                // A broken session after a reboot often shows up as a reset connection; once more from
                // scratch, but only for reads.
                if retry && retries_after_broken_connection(method) {
                    return Err(Fail::Retry);
                }
                return Err(TapoError::unreachable(e).into());
            }
        };
        if reply.code == 401 || reply.code == 403 {
            return Err(if retry { Fail::Retry } else { TapoError::WrongAccount.into() });
        }
        if reply.code != 200 {
            return Err(TapoError::unreachable(format!("HTTP {}", reply.code)).into());
        }
        let plain = match st.session.as_ref().expect("session").decrypt(seq, &reply.body) {
            Ok(p) => p,
            Err(e) => {
                if retry && retries_after_broken_connection(method) {
                    return Err(Fail::Retry);
                }
                return Err(TapoError::unreachable(e.0).into());
            }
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

impl Caller for KlapClient {
    fn call(&self, method: &str, params: Option<Value>) -> TResult<Value> {
        let mut st = self.state.lock().unwrap();
        match self.call_once(&mut st, method, &params, true) {
            Ok(v) => Ok(v),
            Err(Fail::Err(e)) => Err(e),
            Err(Fail::Retry) => {
                st.session = None;
                st.cookie = None;
                match self.call_once(&mut st, method, &params, false) {
                    Ok(v) => Ok(v),
                    Err(Fail::Err(e)) => Err(e),
                    Err(Fail::Retry) => Err(TapoError::unreachable("retry")),
                }
            }
        }
    }
}

/// True when `ip` answers KLAP handshake1 with 48 bytes (the scan's probe: a random seed, nothing else).
pub fn probe(ip: Ipv4Addr, connect_ms: u64, read_ms: u64) -> bool {
    matches!(http::post(ip, "/app/handshake1", &crypto::random(16), None, connect_ms, read_ms, "application/octet-stream"), Ok(r) if r.code == 200 && r.body.len() == 48)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_only() {
        let (l, r) = (vec![0u8; 16], vec![1u8; 16]);
        assert_eq!(choose_auth(&[], &l, &r, &[0; 32]), Err(TapoError::NoAccount));
        let mine = crypto::auth_hashes("alex@example.com", "secret");
        let theirs = crypto::auth_hashes("someone@example.com", "other");
        let server = crypto::server_hash(&theirs[0], &l, &r);
        assert_eq!(choose_auth(&mine, &l, &r, &server), Err(TapoError::WrongAccount));
        let ok = crypto::server_hash(&mine[1], &l, &r);
        assert_eq!(choose_auth(&mine, &l, &r, &ok).unwrap().version, crypto::KlapVersion::V1);
        // Blank or default credentials are never among the candidates.
        let blank = crypto::server_hash(&crypto::auth_hashes("", "")[0], &l, &r);
        assert_eq!(choose_auth(&mine, &l, &r, &blank), Err(TapoError::WrongAccount));
    }

    #[test]
    fn no_account_contacts_nothing() {
        // 192.0.2.1 isn't private: if anything were sent, this would be NotLocal/Unreachable instead.
        let c = KlapClient::new("10.255.255.1".parse().unwrap(), Arc::new(Vec::new));
        assert_eq!(c.call("get_device_info", None), Err(TapoError::NoAccount));
    }
}
