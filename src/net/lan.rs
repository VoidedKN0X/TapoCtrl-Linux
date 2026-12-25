// SPDX-License-Identifier: GPL-3.0-only
//! TapoCtrl only ever connects to addresses on your own network (LanAddress.kt). Every connection goes
//! through [parse] or [is_private]: numeric addresses only (no host names, so no DNS look-up) in a
//! private or link-local range: 10/8, 172.16/12, 192.168/16, 169.254/16, fc00::/7 and fe80::/10, and
//! the shared address space 100.64/10 (never routed on the internet; Tailscale uses it).
//!
//! For checking the app against a simulated device on the phone itself, TAPOCTRL_TEST_LOOPBACK=1 also
//! allows 127.x.x.x, and TAPOCTRL_TEST_HTTP_PORT / _HTTPS_PORT / _UDP_PORT move the ports for those
//! loopback addresses only (a normal user can't listen on 80 or 443). Without it nothing changes.

use std::net::{IpAddr, Ipv4Addr};

/// The simulated-device mode (loopback addresses allowed); off unless the variable is set.
pub fn test_loopback() -> bool {
    crate::test_env("TAPOCTRL_TEST_LOOPBACK").as_deref() == Ok("1")
}

/// A private IPv4 address from text such as "192.168.0.20", or None for anything else.
pub fn parse(text: &str) -> Option<Ipv4Addr> {
    let t = text.trim();
    let parts: Vec<&str> = t.split('.').collect();
    if parts.len() != 4 || parts.iter().any(|p| p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut b = [0u8; 4];
    for (i, p) in parts.iter().enumerate() {
        b[i] = p.parse::<u16>().ok().filter(|v| *v <= 255)? as u8;
    }
    let a = Ipv4Addr::from(b);
    is_private(&IpAddr::V4(a)).then_some(a)
}

pub fn is_private(a: &IpAddr) -> bool {
    match a {
        IpAddr::V4(v) => {
            let b = v.octets();
            b[0] == 10 || (b[0] == 172 && (16..=31).contains(&b[1])) || (b[0] == 192 && b[1] == 168) || (b[0] == 169 && b[1] == 254) || (b[0] == 100 && (64..=127).contains(&b[1])) || (b[0] == 127 && test_loopback())
        }
        IpAddr::V6(v) => {
            let b = v.octets();
            (b[0] & 0xFE) == 0xFC || (b[0] == 0xFE && (b[1] & 0xC0) == 0x80)
        }
    }
}

fn test_port(ip: &Ipv4Addr, var: &str, normal: u16) -> u16 {
    if ip.is_loopback() && test_loopback() {
        if let Some(p) = crate::test_env(var).ok().and_then(|v| v.parse::<u16>().ok()) {
            return p;
        }
    }
    normal
}

/// Port 80 (plugs and bulbs).
pub fn http_port(ip: &Ipv4Addr) -> u16 {
    test_port(ip, "TAPOCTRL_TEST_HTTP_PORT", 80)
}

/// Port 443 (cameras).
pub fn https_port(ip: &Ipv4Addr) -> u16 {
    test_port(ip, "TAPOCTRL_TEST_HTTPS_PORT", 443)
}

/// Port 20002 (TP-Link's discovery).
pub fn udp_port(ip: &Ipv4Addr) -> u16 {
    test_port(ip, "TAPOCTRL_TEST_UDP_PORT", 20002)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_only() {
        for ok in ["192.168.0.20", "10.0.0.5", "172.16.4.1", "169.254.10.10", "100.100.1.2"] {
            assert!(parse(ok).is_some(), "{ok}");
        }
        for bad in ["172.32.0.1", "8.8.8.8", "example.com", "192.168.0.256", "1.2.3", "127.0.0.1", "100.128.0.1"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert!(is_private(&"fe80::1".parse().unwrap()));
        assert!(is_private(&"fd00::1".parse().unwrap()));
        assert!(!is_private(&"2001:db8::1".parse().unwrap()));
    }
}
