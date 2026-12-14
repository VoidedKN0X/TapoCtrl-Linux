// SPDX-License-Identifier: GPL-3.0-only
//! Finds Tapo devices (Discovery.kt), two ways, both local only and both read-only (no device method
//! is ever sent):
//! 1. TP-Link's UDP discovery on port 20002: a broadcast on the Wi-Fi subnet when there is one, and the
//!    same packet to each address on its own (which also crosses a VPN with a route to the network).
//!    It carries a throwaway RSA public key made for this scan.
//! 2. A KLAP probe: POST /app/handshake1 with a random 16-byte seed. Nothing about the account is sent.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::crypto;
use crate::net::lan;

/// A device found on the network. Model, type and MAC are known only when it answered UDP discovery.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Found {
    pub ip: String,
    pub model: Option<String>,
    pub kind_type: Option<String>,
    pub mac: Option<String>,
    /// "KLAP" for current firmware, "AES" for the older securePassthrough firmware.
    pub encryption: Option<String>,
    /// The login version older firmware announces ("lv"): 2 means hashes only.
    pub login_version: Option<i64>,
    pub https: Option<bool>,
}

impl Found {
    pub fn camera(&self) -> bool {
        self.kind_type.as_ref().is_some_and(|t| t.to_uppercase().contains("CAMERA"))
    }
    pub fn legacy(&self) -> bool {
        self.encryption.as_ref().is_some_and(|e| !e.eq_ignore_ascii_case("KLAP")) && !self.camera()
    }
    /// Two answers from the same address (UDP discovery and the KLAP probe) as one.
    pub fn merged_with(&self, o: &Found) -> Found {
        Found {
            ip: self.ip.clone(),
            model: self.model.clone().or(o.model.clone()),
            kind_type: self.kind_type.clone().or(o.kind_type.clone()),
            mac: self.mac.clone().or(o.mac.clone()),
            encryption: self.encryption.clone().or(o.encryption.clone()),
            login_version: self.login_version.or(o.login_version),
            https: self.https.or(o.https),
        }
    }
}

/// How long to wait: short on the phone's own Wi-Fi, longer through a VPN.
#[derive(Clone, Copy)]
pub struct Timing {
    pub connect_ms: u64,
    pub read_ms: u64,
    pub listen_ms: u64,
}

pub const WIFI: Timing = Timing { connect_ms: 700, read_ms: 1500, listen_ms: 1500 };
pub const RANGE: Timing = Timing { connect_ms: 1500, read_ms: 2500, listen_ms: 2500 };
/// At most this many probes at once.
pub const CONCURRENCY: usize = 48;

/// The other 253 addresses of `me`'s /24, in order.
pub fn subnet(me: Ipv4Addr) -> Vec<Ipv4Addr> {
    let b = me.octets();
    (1..=254u8).filter(|x| *x != b[3]).map(|x| Ipv4Addr::new(b[0], b[1], b[2], x)).collect()
}

pub fn broadcast_of(me: Ipv4Addr) -> Ipv4Addr {
    let b = me.octets();
    Ipv4Addr::new(b[0], b[1], b[2], 255)
}

pub fn ip_sort_key(ip: &str) -> u64 {
    ip.split('.').fold(0, |acc, p| acc * 256 + p.parse::<u64>().unwrap_or(0))
}

/// The 16-byte TDP header (version 2, type 0, op 1, payload length, flags 17, 0, a random serial, CRC32
/// of the whole packet computed with 0x5A6B7C8D in the CRC field) followed by the JSON payload.
pub fn discovery_packet(public_key_pem: &str, serial: u32) -> Vec<u8> {
    let payload = json!({"params": {"rsa_key": public_key_pem}}).to_string().into_bytes();
    let mut b = vec![2u8, 0];
    b.extend(1u16.to_be_bytes());
    b.extend((payload.len() as u16).to_be_bytes());
    b.extend([17u8, 0]);
    b.extend(serial.to_be_bytes());
    b.extend(0x5A6B7C8Du32.to_be_bytes());
    b.extend(payload);
    let crc = crypto::crc32(&b);
    b[12..16].copy_from_slice(&crc.to_be_bytes());
    b
}

/// The reply: the same header followed by {"result": {...}, "error_code": 0}. The address the reply
/// came from, not what it claims, is where TapoCtrl will connect.
pub fn parse_reply(data: &[u8], from_ip: &str) -> Option<Found> {
    if data.len() <= 16 {
        return None;
    }
    let v: Value = serde_json::from_slice(&data[16..]).ok()?;
    let r = v.get("result")?.as_object()?;
    let st = |o: Option<&Value>, k: &str| o.and_then(|o| o.get(k)).and_then(Value::as_str).map(str::to_string);
    let schm = r.get("mgt_encrypt_schm");
    let txt = |k: &str| schm.and_then(|s| s.get(k)).map(|x| match x {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    });
    Some(Found {
        ip: from_ip.to_string(),
        model: st(Some(&Value::Object(r.clone())), "device_model"),
        kind_type: st(Some(&Value::Object(r.clone())), "device_type"),
        mac: st(Some(&Value::Object(r.clone())), "mac"),
        encryption: st(schm, "encrypt_type"),
        login_version: txt("lv").and_then(|s| s.parse().ok()),
        https: txt("is_support_https").and_then(|s| s.parse().ok()),
    })
}

/// Sends the discovery packet to the broadcast (if any) and to each target, three rounds, and passes
/// every answer from a private address on.
fn udp_discover(targets: &[Ipv4Addr], broadcast: Option<Ipv4Addr>, listen_ms: u64, stop: &AtomicBool, on: &dyn Fn(Found)) -> std::io::Result<()> {
    let k = crypto::new_rsa();
    let serial = u32::from_be_bytes(crypto::random(4).try_into().unwrap());
    let packet = discovery_packet(&crypto::public_pem_lines(&k), serial);
    drop(k);
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(broadcast.is_some())?;
    socket.set_read_timeout(Some(Duration::from_millis(300)))?;
    let mut buf = vec![0u8; 4096];
    let receive_until = |end: Instant, buf: &mut Vec<u8>| {
        while Instant::now() < end && !stop.load(Ordering::SeqCst) {
            match socket.recv_from(buf) {
                Ok((n, SocketAddr::V4(from))) => {
                    let ip = *from.ip();
                    if lan::is_private(&IpAddr::V4(ip)) {
                        if let Some(f) = parse_reply(&buf[..n], &ip.to_string()) {
                            on(f);
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => {}
            }
        }
    };
    for _ in 0..3 {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Some(b) = broadcast {
            // A VPN may not take broadcasts; the unicast packets below still go.
            let _ = socket.send_to(&packet, SocketAddr::new(IpAddr::V4(b), lan::udp_port(&b)));
        }
        for (i, ip) in targets.iter().enumerate() {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            let _ = socket.send_to(&packet, SocketAddr::new(IpAddr::V4(*ip), lan::udp_port(ip)));
            // A short pause every 32 packets, so a tunnel isn't flooded.
            if i % 32 == 31 {
                receive_until(Instant::now() + Duration::from_millis(20), &mut buf);
            }
        }
        receive_until(Instant::now() + Duration::from_millis(listen_ms), &mut buf);
    }
    Ok(())
}

/// Scans `targets` (private addresses only; anything else is skipped): unicast discovery to each, a
/// broadcast when given, and the KLAP probe to each, at most [CONCURRENCY] at a time. `progress` gets
/// (addresses probed, total); `found` every (merged) answer. Setting `stop` ends it. Blocking.
pub fn scan(targets: Vec<Ipv4Addr>, broadcast: Option<Ipv4Addr>, timing: Timing, stop: Arc<AtomicBool>, progress: Arc<dyn Fn(usize, usize) + Send + Sync>, found: Arc<dyn Fn(Found) + Send + Sync>) -> Vec<Found> {
    let list: Vec<Ipv4Addr> = targets.into_iter().filter(|ip| lan::is_private(&IpAddr::V4(*ip))).collect();
    let all: Arc<Mutex<HashMap<String, Found>>> = Arc::new(Mutex::new(HashMap::new()));
    let add: Arc<dyn Fn(Found) + Send + Sync> = {
        let (all, found) = (all.clone(), found.clone());
        Arc::new(move |f: Found| {
            let merged = {
                let mut m = all.lock().unwrap();
                let merged = match m.get(&f.ip) {
                    Some(old) => old.merged_with(&f),
                    None => f.clone(),
                };
                m.insert(f.ip.clone(), merged.clone());
                merged
            };
            found(merged);
        })
    };
    let udp = {
        let (list, stop, add) = (list.clone(), stop.clone(), add.clone());
        std::thread::spawn(move || {
            let _ = udp_discover(&list, broadcast, timing.listen_ms, &stop, &|f| add(f));
        })
    };
    let total = list.len();
    progress(0, total);
    let next = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicUsize::new(0));
    let list = Arc::new(list);
    let workers: Vec<_> = (0..CONCURRENCY.min(total.max(1)))
        .map(|_| {
            let (list, next, done, stop, add, progress) = (list.clone(), next.clone(), done.clone(), stop.clone(), add.clone(), progress.clone());
            std::thread::spawn(move || {
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(ip) = list.get(i) else { break };
                    if super::klap::probe(*ip, timing.connect_ms, timing.read_ms) {
                        add(Found { ip: ip.to_string(), encryption: Some("KLAP".into()), ..Default::default() });
                    }
                    let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                    if !stop.load(Ordering::SeqCst) {
                        progress(n, total);
                    }
                }
            })
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
    let _ = udp.join();
    let mut out: Vec<Found> = all.lock().unwrap().values().cloned().collect();
    out.sort_by_key(|f| ip_sort_key(&f.ip));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet() {
        let pkt = discovery_packet("KEY", 0x12345678);
        let payload = r#"{"params":{"rsa_key":"KEY"}}"#;
        assert_eq!(pkt.len(), 16 + payload.len());
        assert_eq!(crypto::hex(&pkt[..16]), "02000001001c11001234567810a1deac");
        assert_eq!(&pkt[16..], payload.as_bytes());
    }

    #[test]
    fn reply() {
        let json = r#"{"result":{"device_type":"SMART.TAPOPLUG","device_model":"P110(EU)","ip":"8.8.8.8","mac":"AA-BB-CC-DD-EE-FF","mgt_encrypt_schm":{"encrypt_type":"KLAP","http_port":80,"lv":2}},"error_code":0}"#;
        let mut data = vec![0u8; 16];
        data.extend(json.as_bytes());
        let f = parse_reply(&data, "192.168.1.30").unwrap();
        assert_eq!(f.ip, "192.168.1.30");
        assert_eq!(f.model.as_deref(), Some("P110(EU)"));
        assert_eq!(f.login_version, Some(2));
        assert!(!f.legacy() && !f.camera());
        assert!(parse_reply(&[0u8; 10], "192.168.1.30").is_none());
        assert_eq!(subnet(Ipv4Addr::new(192, 168, 1, 7)).len(), 253);
    }
}
